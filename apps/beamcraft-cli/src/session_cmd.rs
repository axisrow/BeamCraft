// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `session`: one `beamcraft` process holding one opened store, executing one command per
//! stdin line and answering one JSON object per stdout line (`I424`). The mode is strictly
//! opt-in: without `session` the binary behaves exactly as today. There is no socket, no
//! listener and no discovery — the agent starts the process itself and owns its pipes
//! (`AGENTS.md` §3 is satisfied by construction), so the session adds no authentication
//! surface beyond running it.
//!
//! Commands keep the option grammar, the refusals and the JSON shapes of the one-process
//! CLI: every line is dispatched through the same registry routes and adapters. Between
//! `batch-open` and `batch-commit` the modelling commands admit into the in-memory draft
//! (see `session::draft`) and the batch's single commit publishes one revision; a refusal
//! abandons the batch whole, the session stays alive and ready for a new batch, and nothing
//! between the brackets ever touches the store.

use beamcraft_commands::batch::BatchSession;
use beamcraft_commands::registry::{self, Route};
use beamcraft_host::control::{Cancellation, Control};
use beamcraft_host::ids::IdSource;
use beamcraft_host::revision::RevisionStore;
use beamcraft_host::storage::BlobStore;
use beamcraft_json::{Json, Limits};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{OpId, RevisionId};
use session::Refusal;
use std::ffi::OsString;
use std::io::BufRead;

/// Longest stdin line the session accepts; longer input is refused, never truncated.
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// The one option `session` itself takes.
const SESSION_OPTIONS: &[&str] = &["--store"];

/// Runs `session` until stdin ends. The process exit is 0 for a session that started; every
/// command-level refusal is a JSON line, not a process status.
pub fn execute(args: &[OsString]) -> std::process::ExitCode {
    // The command word itself is not an option pair.
    let options = match session_options(args.get(1..).unwrap_or_default()) {
        Ok(options) => options,
        Err(refusal) => return print_refusal(&refusal),
    };
    // A serving session holds its store for as long as it runs, so a compaction cannot start
    // under it (U14) — the shared lease a compaction respects, like the coordinator's.
    let lease = match crate::history_cmd::session_lease(args) {
        Ok(lease) => lease,
        Err((json, _)) => {
            let _ = print_json(&json, false);
            return std::process::ExitCode::from(2);
        }
    };
    let store = match BlobStore::new(&options.store) {
        Ok(blobs) => RevisionStore::new(blobs),
        Err(e) => {
            let _ = print_refusal(&Refusal::new(e.code(), "the store could not be opened"));
            return std::process::ExitCode::from(2);
        }
    };
    // Bound by name: `let _` would drop the lease (and the lock) right here.
    let _lease = lease;
    if print_json(
        &Json::object([("outcome", Json::text("session_ready"))]),
        false,
    )
    .is_err()
    {
        return std::process::ExitCode::from(3);
    }
    let mut session = Session::new(&store, options.store);
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => return exit_after(&mut session),
        };
        if line.len() > MAX_LINE_BYTES {
            let _ = print_refusal(&Refusal::new(
                ErrorCode::LimitExceeded,
                "the command line exceeds the session line budget",
            ));
            continue;
        }
        match tokenize(&line) {
            Ok(tokens) if tokens.is_empty() => continue,
            Ok(tokens) => {
                let word = tokens
                    .first()
                    .map(String::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let batch_was_open = session.batch.is_open();
                for (json, exit) in session.run_line(tokens) {
                    let landed =
                        crate::report::session_write_landed(Some(&word), exit, batch_was_open);
                    let _ = print_json(&json, landed);
                }
            }
            Err(message) => {
                let _ = print_refusal(&Refusal::invalid(message));
            }
        }
    }
    exit_after(&mut session)
}

/// A session that ends while a batch is open abandons the batch: nothing was on disk, so
/// there is nothing to recover and the JSON line says so before the process exits.
fn exit_after(session: &mut Session<'_>) -> std::process::ExitCode {
    if let Some(commands) = session.abandon_batch() {
        let _ = print_json(
            &Json::object([
                ("outcome", Json::text("batch_abandoned")),
                ("reason", Json::text("the session ended with an open batch")),
                ("commands", Json::uint(commands as u64)),
            ]),
            false,
        );
    }
    std::process::ExitCode::SUCCESS
}

/// The parsed options of one `session` invocation.
struct SessionOptions {
    store: String,
}

fn session_options(args: &[OsString]) -> Result<SessionOptions, Refusal> {
    let (pairs, remainder) = args.as_chunks::<2>();
    let mut store = None;
    for [key, value] in pairs {
        let key = key
            .to_str()
            .ok_or_else(|| invalid_session("options are not text"))?;
        let value = value
            .to_str()
            .ok_or_else(|| invalid_session("options are not text"))?;
        if !SESSION_OPTIONS.contains(&key) {
            return Err(invalid_session(
                "unknown session option; session takes only --store",
            ));
        }
        if store.replace(value.to_owned()).is_some() {
            return Err(invalid_session("an option is given twice"));
        }
    }
    if !remainder.is_empty() {
        return Err(invalid_session("a value is missing"));
    }
    let store = store.ok_or_else(|| invalid_session("--store is required"))?;
    Ok(SessionOptions { store })
}

/// The running session: the store it holds and the operation ids its open batch carried.
/// The batch guard lives here, so the draft stays open between the bracket lines. Crate
/// visible: `run-script` runs its script entries through the same struct (`#738`).
pub(crate) struct Session<'a> {
    store: &'a RevisionStore,
    root: String,
    batch: BatchSession<'a>,
}

impl<'a> Session<'a> {
    pub(crate) fn new(store: &'a RevisionStore, root: String) -> Self {
        Self {
            store,
            root,
            batch: BatchSession::new(store),
        }
    }

    pub(crate) fn abandon_batch(&mut self) -> Option<usize> {
        self.batch.abandon()
    }

    /// Runs one line: a batch word or a command through its own adapter. A command refused
    /// inside an open batch abandons the batch whole after its refusal line, exactly as the
    /// design promises: nothing partial is ever published, and the session stays alive.
    /// Returns the answers in print order: the command's own JSON and, when the refusal
    /// abandons an open batch, the abandonment line after it. Callers decide the transport
    /// (the session prints each; `run-script` collects them into its summary).
    pub(crate) fn run_line(&mut self, tokens: Vec<String>) -> Vec<(Json, u8)> {
        let tokens = expand_equals_tokens(tokens);
        let word = tokens
            .first()
            .map(|token| token.as_str())
            .unwrap_or_default()
            .to_owned();
        let tail = tokens.get(1..).unwrap_or_default();
        let (json, exit) = match word.as_str() {
            "batch-open" => self.batch_open(tail),
            "batch-commit" => self.batch_commit(tail),
            "batch-abort" => self.batch_abort(),
            _ => self.command(word, tokens),
        };
        let checked = crate::check_cmd::completed_check(&json);
        let mut answers = vec![(json, exit)];
        if exit != 0
            && !checked
            && let Some(abandoned) = self.abandon_batch()
        {
            answers.push((
                Json::object([
                    ("outcome", Json::text("batch_abandoned")),
                    (
                        "reason",
                        Json::text("a command inside the batch was refused"),
                    ),
                    ("commands", Json::uint(abandoned as u64)),
                ]),
                0,
            ));
        }
        answers
    }

    /// Dispatches one command line through the registry: the same routes, refusals and JSON
    /// shapes as the one-process CLI.
    fn command(&mut self, word: String, tokens: Vec<String>) -> (Json, u8) {
        let route = registry::route(&OsString::from(word.as_str()));
        if route.is_some_and(|route| {
            matches!(
                route,
                Route::Session
                    | Route::Batch
                    | Route::Script
                    | Route::Export
                    | Route::ExportView
                    | Route::ScreenshotView
                    | Route::Coordinator
            )
        }) {
            let refusal = invalid_session("this command cannot run inside a session");
            return (refusal_json(&refusal), refusal_exit(refusal.code));
        }
        if let Err(refusal) = self.check_command(&tokens, route) {
            return (refusal_json(&refusal), refusal_exit(refusal.code));
        }
        let args = tokens.into_iter().map(OsString::from).collect::<Vec<_>>();
        crate::dispatch(route, &args)
    }

    /// The session-level admission rules of one command line: the store must be the session's
    /// own, an operation id may not repeat inside the open batch, and only modelling commands
    /// may run between the brackets (their writes route through the draft, so nothing can
    /// escape a batch by writing the store behind its back; the workspace words commit
    /// directly and are excluded by name).
    fn check_command(&mut self, tokens: &[String], route: Option<Route>) -> Result<(), Refusal> {
        let given_store = option_value(tokens, "--store");
        if given_store.is_some_and(|store| store != self.root) {
            return Err(invalid_session(
                "the command names another store than the session holds",
            ));
        }
        // The checker only reads a committed revision, even during a draft batch.
        if !self.batch.is_open() || route == Some(Route::Check) {
            return Ok(());
        }
        let word = tokens.first().map(String::as_str).unwrap_or_default();
        let operation = option_value(tokens, "--op-id").and_then(|op| OpId::parse(op).ok());
        self.batch
            .admit_with_kind(route, word, operation, option_value(tokens, "--kind"))
    }

    /// `batch-open`: pins the verified head as the base the whole batch builds on and commits
    /// against. A store without a revision is refused: the first revision belongs outside a
    /// batch. A refusal carries its own exit, so a script summary counts it; when a batch is
    /// already open, the refusal abandons it through the same rule as any refused command.
    fn batch_open(&mut self, options: &[String]) -> (Json, u8) {
        match batch_word_options(options).and_then(|()| self.batch_open_at(None)) {
            Ok(json) => (json, 0),
            Err(refusal) => (refusal_json(&refusal), refusal_exit(refusal.code)),
        }
    }

    pub(crate) fn batch_open_at(
        &mut self,
        expected: Option<ContentDigest>,
    ) -> Result<Json, Refusal> {
        let opened = self.batch.open_at(expected)?;
        Ok(Json::object([
            ("outcome", Json::text("batch_opened")),
            ("base", Json::text(opened.manifest.to_string())),
            ("base_sequence", Json::uint(opened.sequence)),
        ]))
    }

    /// `batch-commit`: ends the draft and publishes its accumulated state as one revision.
    /// A refusal (a moved head, a budget overrun) fails the batch whole; the session stays
    /// alive and the next commands run against the unchanged store. The refusal carries its
    /// own exit, so a script summary counts a commit that consumed the batch and published
    /// nothing as failed; a refusal never doubles as the abandonment trigger, which stays
    /// the draft being open after the line.
    pub(crate) fn batch_commit(&mut self, options: &[String]) -> (Json, u8) {
        let parsed = match batch_commit_options(options) {
            Ok(parsed) => parsed,
            Err(refusal) => return (refusal_json(&refusal), refusal_exit(refusal.code)),
        };
        if !self.batch.is_open() {
            let refusal = invalid_session("no draft batch is open");
            return (refusal_json(&refusal), refusal_exit(refusal.code));
        }
        let control = match parsed.control() {
            Ok(control) => control,
            Err(refusal) => return (refusal_json(&refusal), refusal_exit(refusal.code)),
        };
        let revision_id = parsed.revision_id();
        match self.batch.commit(
            parsed.op,
            &revision_id,
            &control,
            &mut beamcraft_host::revision::NoFault,
        ) {
            Ok(done) => {
                let outcome = if done.committed.outcome
                    == beamcraft_host::revision::CommitOutcome::Replayed
                {
                    "batch_replayed"
                } else {
                    "batch_committed"
                };
                let mut fields = Json::Object(Default::default());
                if let Json::Object(entries) = &mut fields {
                    entries.insert("outcome".to_owned(), Json::text(outcome));
                    entries.insert("commands".to_owned(), Json::uint(done.commands as u64));
                    entries.insert("op_id".to_owned(), Json::text(parsed.op.to_string()));
                    entries.insert(
                        "revision_id".to_owned(),
                        Json::text(revision_id.to_string()),
                    );
                    entries.insert("revision".to_owned(), revision_object(&done.committed.info));
                }
                // The draft was consumed above, so the reply checks the resulting revision
                // (Q03 slice 5, contract sections 10-11), not the pre-batch head; a failure
                // of the follow-up check reports the checks as unavailable and leaves the
                // successful commit result and its exit code alone.
                if !crate::check_cmd::checks_opted_out() {
                    let checks = crate::check_cmd::summary_for_store(self.store, &fields);
                    fields = crate::check_cmd::insert_checks(fields, checks);
                }
                (fields, 0)
            }
            Err(refusal) => (refusal_json(&refusal), refusal_exit(refusal.code)),
        }
    }

    /// `batch-abort`: abandons the open draft. Nothing was published, so there is nothing to
    /// undo and the store keeps the revision the batch was pinned on.
    fn batch_abort(&mut self) -> (Json, u8) {
        match self.abandon_batch() {
            Some(commands) => (
                Json::object([
                    ("outcome", Json::text("batch_abandoned")),
                    ("commands", Json::uint(commands as u64)),
                ]),
                0,
            ),
            None => {
                let refusal = invalid_session("no draft batch is open");
                (refusal_json(&refusal), refusal_exit(refusal.code))
            }
        }
    }
}

/// The `--op-id`/`--revision-id` of a `batch-commit` line, with fresh defaults.
struct BatchCommitOptions {
    op: OpId,
    revision: RevisionId,
    timeout_ms: Option<u64>,
    cancel_after_ms: Option<u64>,
}

impl BatchCommitOptions {
    fn revision_id(&self) -> RevisionId {
        self.revision
    }

    /// The control the commit runs under: the same bounds and semantics as the store-level
    /// commands' `--timeout-ms` / `--cancel-after-ms`.
    fn control(&self) -> Result<Control, Refusal> {
        let cancellation = Cancellation::default();
        if let Some(ms) = self.cancel_after_ms {
            if ms == 0 {
                cancellation.cancel();
            } else {
                let token = cancellation.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    token.cancel();
                });
            }
        }
        Control::new(self.timeout_ms, cancellation)
            .map_err(|e| Refusal::new(e.code, "the commit control is invalid"))
    }
}

fn batch_commit_options(options: &[String]) -> Result<BatchCommitOptions, Refusal> {
    let mut ids = IdSource::system();
    let fresh_id = |ids: &mut IdSource, what: &'static str| {
        ids.next_id()
            .map_err(|_| invalid_session(what))
            .map(|id| id.to_string())
    };
    let mut op = OpId::parse(&fresh_id(
        &mut ids,
        "no operation identity could be generated",
    )?)
    .map_err(|_| invalid_session("no operation identity could be generated"))?;
    let mut revision = None;
    let mut timeout_ms = None;
    let mut cancel_after_ms = None;
    let (pairs, remainder) = options.as_chunks::<2>();
    for [key, value] in pairs {
        let value = value.as_str();
        match key.as_str() {
            "--op-id" => {
                op = OpId::parse(value).map_err(|_| invalid_session("--op-id is malformed"))?
            }
            "--revision-id" => {
                revision = Some(
                    RevisionId::parse(value)
                        .map_err(|_| invalid_session("--revision-id is malformed"))?,
                )
            }
            "--timeout-ms" => {
                timeout_ms = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| invalid_session("--timeout-ms is malformed"))?,
                )
            }
            "--cancel-after-ms" => {
                let ms = value
                    .parse::<u64>()
                    .map_err(|_| invalid_session("--cancel-after-ms is malformed"))?;
                if ms > 120000 {
                    return Err(invalid_session("--cancel-after-ms is out of bounds"));
                }
                cancel_after_ms = Some(ms);
            }
            _ => {
                return Err(invalid_session(
                    "unknown batch-commit option; it takes only identity and control options",
                ));
            }
        }
    }
    if !remainder.is_empty() {
        return Err(invalid_session("a value is missing"));
    }
    let revision = match revision {
        Some(revision) => revision,
        None => RevisionId::parse(&fresh_id(
            &mut ids,
            "no revision identity could be generated",
        )?)
        .map_err(|_| invalid_session("no revision identity could be generated"))?,
    };
    Ok(BatchCommitOptions {
        op,
        revision,
        timeout_ms,
        cancel_after_ms,
    })
}

/// `batch-open` and `batch-abort` take no options.
fn batch_word_options(options: &[String]) -> Result<(), Refusal> {
    if !options.is_empty() {
        return Err(invalid_session(
            "unknown option; this batch word takes no options",
        ));
    }
    Ok(())
}

/// The option grammar of the batch words, shared by the session loop and the one-shot
/// path: the one-shot path parses first, so an unlisted option is refused as unknown
/// before its own context refusal.
pub(crate) fn check_batch_options(word: &str, options: &[OsString]) -> Result<(), Refusal> {
    let mut text = Vec::with_capacity(options.len());
    for option in options {
        text.push(
            option
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid_session("options are not text"))?,
        );
    }
    match word {
        "batch-open" | "batch-abort" => batch_word_options(&text),
        _ => batch_commit_options(&text).map(|_| ()),
    }
}

/// The value of one option in a tokenized line, for the session's own checks.
pub(crate) fn option_value<'a>(tokens: &'a [String], name: &str) -> Option<&'a str> {
    tokens
        .iter()
        .zip(tokens.iter().skip(1))
        .find(|(key, _)| key.as_str() == name)
        .map(|(_, value)| value.as_str())
}

/// Splits one `--key=value` token into the option and its value, the pair grammar every
/// adapter parses (`#854`): a value may itself hold `=`, so only the first splits. `None`
/// for anything else — a bare option, a value that merely contains `=`, a `--` with an
/// empty name — passes through untouched.
fn split_equals(token: &str) -> Option<(&str, &str)> {
    let rest = token.strip_prefix("--")?;
    let at = rest.find('=')?;
    if rest[..at].is_empty() {
        return None;
    }
    Some((&token[..2 + at], &rest[at + 1..]))
}

/// Expands every `--key=value` token of a session or script line into the option and its
/// value before dispatch, so the natural spelling answers exactly as the separated pairs.
pub(crate) fn expand_equals_tokens(tokens: Vec<String>) -> Vec<String> {
    let mut expanded = Vec::with_capacity(tokens.len());
    for token in tokens {
        match split_equals(&token) {
            Some((key, value)) => {
                expanded.push(key.to_owned());
                expanded.push(value.to_owned());
            }
            None => expanded.push(token),
        }
    }
    expanded
}

/// The same expansion for the argv of the one-process CLI; a token that is not text is
/// passed through, for the adapter to refuse with its own message.
pub(crate) fn expand_equals_args(args: Vec<OsString>) -> Vec<OsString> {
    let mut expanded = Vec::with_capacity(args.len());
    for arg in args {
        match arg.to_str().and_then(split_equals) {
            Some((key, value)) => {
                expanded.push(OsString::from(key));
                expanded.push(OsString::from(value));
            }
            None => expanded.push(arg),
        }
    }
    expanded
}

fn invalid_session(message: &'static str) -> Refusal {
    Refusal::new(ErrorCode::InvalidArgument, message)
}

/// The process exit status a refusal would carry as a one-process command; the session
/// itself stays alive and the status only decides batch abandonment.
pub(crate) fn refusal_exit(code: ErrorCode) -> u8 {
    match code {
        ErrorCode::OutcomeUnknown => 4,
        ErrorCode::BackendUnavailable => 3,
        _ => 2,
    }
}

/// One JSON object per stdout line: compact, newline-terminated. `landed` marks the success
/// of a write command, so a reply that exceeds the encoder budgets is replaced by the line
/// that says the write landed instead of the old rejected line (issue 865).
pub(crate) fn print_json(json: &Json, landed: bool) -> Result<(), ()> {
    use std::io::Write;
    match json.encode(&Limits::DEFAULT) {
        Ok(bytes) => {
            let mut out = std::io::stdout().lock();
            out.write_all(&bytes)
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush())
                .map_err(|_| ())
        }
        Err(_) => {
            let (line, _) = crate::report::over_budget_reply(json, landed);
            let mut out = std::io::stdout().lock();
            out.write_all(line.as_bytes())
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush())
                .map_err(|_| ())
        }
    }
}

/// The revision summary as one nested JSON object.
fn revision_object(info: &beamcraft_host::revision::RevisionInfo) -> Json {
    let mut object = Json::Object(Default::default());
    if let Json::Object(entries) = &mut object {
        for (key, value) in crate::revision::revision_fields(info) {
            entries.insert(key.to_owned(), value);
        }
    }
    object
}

/// The refusal JSON of a session-shaped answer; the sibling modes print the same shape.
pub(crate) fn refusal_json(refusal: &Refusal) -> Json {
    Json::object([
        (
            "outcome",
            Json::text(if refusal.code == ErrorCode::OutcomeUnknown {
                "outcome_unknown"
            } else if refusal.code == ErrorCode::Cancelled {
                "cancelled"
            } else {
                "rejected"
            }),
        ),
        ("code", Json::text(refusal.code.as_str())),
        ("message", Json::text(refusal.message)),
        ("observed_context", Json::Null),
        ("diagnostics", Json::Array(vec![])),
    ])
}

fn print_refusal(refusal: &Refusal) -> std::process::ExitCode {
    if print_json(&refusal_json(refusal), false).is_err() {
        return std::process::ExitCode::from(3);
    }
    std::process::ExitCode::from(2)
}

/// Splits one command line into tokens: whitespace-separated, with `'…'` literal and `"…"`
/// quoted values (`\"` and `\\` escape inside double quotes). An unterminated quote is an
/// error, never a silent truncation.
fn tokenize(line: &str) -> Result<Vec<String>, &'static str> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut started = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => {
                if started {
                    tokens.push(std::mem::take(&mut token));
                    started = false;
                }
            }
            '\'' | '"' => {
                started = true;
                let closing = c;
                loop {
                    let Some(escaped) = chars.next() else {
                        return Err("the line ends inside a quoted value");
                    };
                    if escaped == closing {
                        break;
                    }
                    if escaped == '\\' && closing == '"' {
                        match chars.next() {
                            Some(next) => token.push(next),
                            None => return Err("the line ends inside an escape"),
                        }
                    } else {
                        token.push(escaped);
                    }
                }
            }
            _ => {
                started = true;
                token.push(c);
            }
        }
    }
    if started {
        tokens.push(token);
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    fn tokens(line: &str) -> Vec<String> {
        tokenize(line).unwrap()
    }

    #[test]
    fn plain_lines_split_on_whitespace() {
        assert_eq!(
            tokens("create-member --store /tmp/s --length 6000"),
            ["create-member", "--store", "/tmp/s", "--length", "6000"]
        );
    }

    #[test]
    fn quoted_values_keep_their_spaces_and_escapes() {
        assert_eq!(
            tokens("--name 'Main Beam' --note \"a \\\"wide\\\" flange\""),
            ["--name", "Main Beam", "--note", "a \"wide\" flange"]
        );
        // Single quotes are literal: no escape processing inside them.
        assert_eq!(tokens("--name 'a\\b'"), ["--name", "a\\b"]);
    }

    #[test]
    fn an_unterminated_quote_is_an_error() {
        assert!(tokenize("--name 'Main").is_err());
        assert!(tokenize("--name \"wide\\").is_err());
    }

    #[test]
    fn empty_lines_are_empty_tokens() {
        assert!(tokens("").is_empty());
        assert!(tokens("   ").is_empty());
    }

    #[test]
    fn option_values_are_found_by_name() {
        let line = tokens("--store /tmp/s --op-id 01900000-0000-7000-8000-00000000000a");
        assert_eq!(
            option_value(&line, "--op-id"),
            Some("01900000-0000-7000-8000-00000000000a")
        );
        assert_eq!(option_value(&line, "--revision-id"), None);
    }

    #[test]
    fn an_inline_value_expands_into_the_option_and_its_value() {
        // The natural `--key=value` spelling (`#854`): the first `=` splits, so a value
        // that itself holds one stays whole.
        assert_eq!(
            expand_equals_tokens(vec![
                "--contour=-250,0,0;-250,400,0".to_owned(),
                "--name".to_owned(),
                "a=b plate".to_owned(),
            ]),
            vec!["--contour", "-250,0,0;-250,400,0", "--name", "a=b plate"]
        );
        // A bare option, a lone `--` with an empty name and a value token pass through.
        assert_eq!(
            expand_equals_tokens(vec![
                "--width".to_owned(),
                "--=".to_owned(),
                "300".to_owned()
            ]),
            vec!["--width", "--=", "300"]
        );
        // The session's own option grammar accepts the spelling too.
        assert_eq!(
            expand_equals_tokens(vec![
                "--op-id=01900000-0000-7000-8000-00000000000a".to_owned()
            ]),
            vec!["--op-id", "01900000-0000-7000-8000-00000000000a"]
        );
    }
}
