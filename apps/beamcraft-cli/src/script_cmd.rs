// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `run-script`: one `beamcraft` process holding one opened store, executing the commands
//! of one JSON script file in order and answering one JSON summary (`#738`). The commands
//! are not a new interpreter: every entry dispatches through the same registry routes and
//! session machinery as the one-process CLI and a `session` line, so the per-command
//! refusals and JSON shapes are identical, and the batch words work inside a script the
//! way they work inside a session (a refusal abandons the batch whole). The mode is the
//! file-transport sibling of `session`: where the session reads stdin lines, `run-script`
//! reads the whole script up front, so a driver that cannot interleave pipe writes and
//! reads (a test harness, a queued build step) amortizes the process start, the store open
//! and the revision-chain verification of many commands into one invocation.
//! A task screenshot adds approval preflight and a full check of the committed result.
//! An atomic script pins the head digest and publishes all batchable edits as one revision.

use beamcraft_host::revision::RevisionStore;
use beamcraft_host::storage::BlobStore;
use beamcraft_json::{Json, Limits};
use beamcraft_model::digest::ContentDigest;
use session::Refusal;
use std::ffi::OsString;

/// Longest script file `run-script` reads; larger input is refused, never truncated.
const MAX_SCRIPT_BYTES: usize = 32 * 1024 * 1024;

/// Runs the script to the end. The process exit is 0 for a script that executed (a
/// command-level refusal is an entry of the summary, not a process status, as in a
/// session); every script-level problem — options, file, JSON shape, store, lease — is a
/// JSON refusal with exit 2. Task delivery also requires a saved screenshot.
pub fn execute(args: &[OsString]) -> std::process::ExitCode {
    let options = match script_options(args.get(1..).unwrap_or_default()) {
        Ok(options) => options,
        Err(refusal) => return print_refusal(&refusal),
    };
    // A serving script holds its store for as long as it runs, so a compaction cannot
    // start under it (U14) — the shared lease a compaction respects, under the
    // run-script word itself.
    let lease_args = ["run-script", "--store", &options.store].map(OsString::from);
    let lease = match crate::history_cmd::script_lease(&lease_args) {
        Ok(lease) => lease,
        Err((json, _)) => {
            let _ = crate::session_cmd::print_json(&json, false);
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
    if options.task_screenshot.is_some()
        && let Err(rejected) = crate::check_cmd::task_preflight(&store)
    {
        return print_reply(&rejected, 2);
    }
    let script = match read_script(&options.file) {
        Ok(script) => script,
        Err(refusal) => return print_refusal(&refusal),
    };
    // Bound by name: `let _` would drop the lease (and the lock) right here.
    let _lease = lease;
    let mut session = crate::session_cmd::Session::new(&store, options.store.clone());
    if let Some(base) = options.atomic_base {
        return execute_atomic(&mut session, script, base);
    }
    let mut replies = Vec::new();
    let mut failed = 0u64;
    let mut refused = false;
    for tokens in script {
        for (json, exit) in session.run_line(tokens) {
            if exit != 0 {
                failed += 1;
                refused |= !crate::check_cmd::completed_check(&json);
            }
            replies.push(Json::object([
                ("exit", Json::uint(u64::from(exit))),
                ("reply", json),
            ]));
        }
    }
    // A script that ends with an open batch abandons it, exactly as a session's EOF does:
    // nothing was on disk, so there is nothing to recover and the summary says so.
    let abandoned = session.abandon_batch();
    if let Some(commands) = abandoned {
        replies.push(Json::object([
            ("exit", Json::uint(0)),
            (
                "reply",
                Json::object([
                    ("outcome", Json::text("batch_abandoned")),
                    ("reason", Json::text("the script ended with an open batch")),
                    ("commands", Json::uint(commands as u64)),
                ]),
            ),
        ]));
    }
    let summary = Json::object([
        ("outcome", Json::text("script_complete")),
        ("commands", Json::uint(replies.len() as u64)),
        ("failed", Json::uint(failed)),
        ("replies", Json::Array(vec![])),
    ]);
    let (summary, exit) = match options.task_screenshot {
        Some(out) => {
            let reason = if abandoned.is_some() {
                Some("the script ended with an open batch")
            } else if refused {
                Some("a script command was refused")
            } else {
                None
            };
            complete_task(&store, &options.store, &out, reason, summary)
        }
        None => (summary, 0),
    };
    print_reply(&script_envelope(summary, replies), exit)
}

/// Runs eligible commands against a single pinned draft and publishes once. No line is
/// dispatched after a failure, even if the session already abandoned the draft.
fn execute_atomic(
    session: &mut crate::session_cmd::Session<'_>,
    script: Vec<Vec<String>>,
    base: ContentDigest,
) -> std::process::ExitCode {
    use beamcraft_commands::{batch, registry};
    if script.is_empty()
        || script.iter().any(|tokens| {
            tokens.first().is_none_or(|word| {
                registry::route(&OsString::from(word)).is_none_or(|route| {
                    !batch::batchable_with_kind(
                        route,
                        word,
                        crate::session_cmd::option_value(tokens, "--kind"),
                    )
                })
            })
        })
    {
        return print_refusal(&invalid_script(
            "an atomic script requires batchable commands",
        ));
    }
    if let Err(refusal) = session.batch_open_at(Some(base)) {
        return print_refusal(&refusal);
    }
    for tokens in script {
        for (reply, exit) in session.run_line(tokens) {
            if exit != 0 {
                return print_atomic_result(&reply, exit);
            }
        }
    }
    let (reply, exit) = session.batch_commit(&[]);
    print_atomic_result(&reply, exit)
}

fn print_atomic_result(reply: &Json, exit: u8) -> std::process::ExitCode {
    // The only success here is `batch-commit`'s: its reply names a landed revision, so an
    // over-budget reply must say committed, not rejected (issue 865).
    if crate::session_cmd::print_json(reply, exit == 0).is_err() {
        return std::process::ExitCode::from(3);
    }
    std::process::ExitCode::from(exit)
}

fn complete_task(
    store: &RevisionStore,
    root: &str,
    out: &str,
    refused: Option<&'static str>,
    mut summary: Json,
) -> (Json, u8) {
    let (checks, pin) = crate::check_cmd::task_delivery_check(store);
    let (screenshot, exit) = match (refused, pin) {
        (Some(reason), _) => (crate::session_cmd::refusal_json(&invalid_script(reason)), 2),
        (None, Some(pin)) => {
            let args = ["screenshot-view", "--store", root, "--out", out].map(OsString::from);
            crate::view_screenshot::execute(&args, Some(pin))
        }
        (None, None) => return (crate::check_cmd::insert_checks(summary, checks), 2),
    };
    if let Json::Object(entries) = &mut summary {
        entries.insert("task_screenshot".to_owned(), screenshot);
    }
    (crate::check_cmd::insert_checks(summary, checks), exit)
}

/// Adds as many per-command replies as fit alongside the final verdict.
fn script_envelope(mut summary: Json, mut replies: Vec<Json>) -> Json {
    // The envelope is one reply like any other and stays inside the output budget the
    // same way as the write summaries. Retain the oldest replies and count omissions.
    let mut omitted = 0u64;
    while let Json::Object(entries) = &mut summary {
        entries.insert("replies".to_owned(), Json::Array(replies.clone()));
        if omitted != 0 {
            entries.insert("replies_omitted".to_owned(), Json::uint(omitted));
        }
        if summary.encode(&Limits::DEFAULT).is_ok() {
            break;
        }
        let Some(reply) = replies.pop() else {
            break;
        };
        if crate::check_cmd::task_configured()
            && let Ok(checks) = reply.get("reply").and_then(|reply| reply.get("checks"))
        {
            crate::check_cmd::write_task_report(checks.clone());
        }
        omitted += 1;
    }
    summary
}

/// The parsed options of one `run-script` invocation.
struct ScriptOptions {
    store: String,
    file: String,
    task_screenshot: Option<String>,
    atomic_base: Option<ContentDigest>,
}

fn script_options(args: &[OsString]) -> Result<ScriptOptions, Refusal> {
    let (pairs, remainder) = args.as_chunks::<2>();
    let mut store = None;
    let mut file = None;
    let mut task_screenshot = None;
    let mut atomic_base = None;
    for [key, value] in pairs {
        let key = key
            .to_str()
            .ok_or_else(|| invalid_script("options are not text"))?;
        let value = value
            .to_str()
            .ok_or_else(|| invalid_script("options are not text"))?;
        let slot = match key {
            "--store" => &mut store,
            "--file" => &mut file,
            "--task-screenshot" if !value.is_empty() && value.len() <= 4096 => &mut task_screenshot,
            "--task-screenshot" => {
                return Err(invalid_script("the screenshot path is not bounded"));
            }
            "--atomic-base" => &mut atomic_base,
            _ => {
                return Err(invalid_script(
                    "unknown run-script option; use --store, --file and optionally --task-screenshot or --atomic-base",
                ));
            }
        };
        if slot.replace(value.to_owned()).is_some() {
            return Err(invalid_script("an option is given twice"));
        }
    }
    if !remainder.is_empty() {
        return Err(invalid_script("a value is missing"));
    }
    let store = store.ok_or_else(|| invalid_script("--store is required"))?;
    let file = file.ok_or_else(|| invalid_script("--file is required"))?;
    if task_screenshot.is_some() && atomic_base.is_some() {
        return Err(invalid_script(
            "the task screenshot mode does not combine with --atomic-base",
        ));
    }
    let atomic_base = atomic_base
        .as_deref()
        .map(str::parse)
        .transpose()
        .map_err(|_| invalid_script("--atomic-base requires a manifest digest"))?;
    Ok(ScriptOptions {
        store,
        file,
        task_screenshot,
        atomic_base,
    })
}

/// Reads and shapes the script: a JSON array of command lines, each an array of the
/// option tokens the one-process CLI would take (first token the command word). Token
/// values arrive exactly as authored — there is no quoting layer. A token may be a JSON
/// string, number or boolean: the number's spelling and the boolean's name are the option
/// text (`#854`), so an author need not quote every dimension.
fn read_script(path: &str) -> Result<Vec<Vec<String>>, Refusal> {
    let bytes = beamcraft_commands::source_file::read_file(path, MAX_SCRIPT_BYTES)
        .map_err(|e| Refusal::new(e, "the script file could not be read"))?;
    let json = beamcraft_json::decode(&bytes, &Limits::DEFAULT)
        .map_err(|_| invalid_script("the script file is not a JSON document within the bounds"))?;
    let entries = json
        .array()
        .map_err(|_| invalid_script("the script is a JSON array of command lines"))?;
    entries
        .iter()
        .map(|entry| {
            let items = entry
                .array()
                .map_err(|_| invalid_script("a script entry is an array of option tokens"))?;
            let mut tokens = Vec::with_capacity(items.len());
            for item in items {
                tokens.push(
                    scalar_token(item)
                        .ok_or_else(|| {
                            invalid_script(
                                "a script entry token must be a string, number or boolean; null and nested values are not option text",
                            )
                        })?,
                );
            }
            if tokens.is_empty() {
                return Err(invalid_script("a script entry names no command"));
            }
            Ok(tokens)
        })
        .collect()
}

/// The option text of one script token: a string as it stands, a number by its spelling,
/// a boolean by its name; nothing else is option text.
fn scalar_token(item: &Json) -> Option<String> {
    match item {
        Json::String(text) => Some(text.clone()),
        Json::Number(spelling) => Some(spelling.clone()),
        Json::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

fn invalid_script(message: &'static str) -> Refusal {
    Refusal::new(beamcraft_model::error::ErrorCode::InvalidArgument, message)
}

fn print_refusal(refusal: &Refusal) -> std::process::ExitCode {
    print_reply(&crate::session_cmd::refusal_json(refusal), 2)
}

fn print_reply(reply: &Json, exit: u8) -> std::process::ExitCode {
    if crate::session_cmd::print_json(reply, false).is_err() {
        return std::process::ExitCode::from(3);
    }
    std::process::ExitCode::from(exit)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    fn script(json: &str) -> Result<Vec<Vec<String>>, Refusal> {
        let path = std::env::temp_dir().join(format!(
            "beamcraft-script-parse-{}-{}.json",
            std::process::id(),
            json.len()
        ));
        std::fs::write(&path, json).unwrap();
        let parsed = read_script(path.to_str().unwrap());
        let _ = std::fs::remove_file(&path);
        parsed
    }

    #[test]
    fn a_script_is_an_array_of_token_arrays() {
        let parsed = script(r#"[["define-material","--grade","X"],["open-revision"]]"#).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], vec!["define-material", "--grade", "X"]);
        assert_eq!(parsed[1], vec!["open-revision"]);
    }

    #[test]
    fn a_script_entry_needs_at_least_one_string_token() {
        assert!(script("[]").unwrap().is_empty());
        assert!(script(r#"[["create-plate"]]"#).is_ok());
        assert!(
            script(r#"["create-plate"]"#)
                .unwrap_err()
                .message
                .contains("entry")
        );
        assert!(
            script(r#"[[]]"#)
                .unwrap_err()
                .message
                .contains("no command")
        );
        // A number's spelling and a boolean's name are option text (`#854`); a null or a
        // nested value is not.
        assert_eq!(
            script(r#"[["create-plate","--width",300,"--normalize-winding",true]]"#).unwrap(),
            vec![vec![
                "create-plate",
                "--width",
                "300",
                "--normalize-winding",
                "true"
            ]]
        );
        assert!(
            script(r#"[["a",null]]"#)
                .unwrap_err()
                .message
                .contains("string, number or boolean")
        );
        assert!(
            script(r#"[["a",["b"]]]"#)
                .unwrap_err()
                .message
                .contains("string, number or boolean")
        );
        assert!(script("not json").is_err());
    }

    #[test]
    fn options_require_store_and_file() {
        let args: Vec<OsString> = ["--store", "/tmp/s", "--file", "/tmp/c.json"]
            .iter()
            .map(OsString::from)
            .collect();
        let parsed = script_options(&args).unwrap();
        assert_eq!(parsed.store, "/tmp/s");
        assert_eq!(parsed.file, "/tmp/c.json");
        assert!(parsed.task_screenshot.is_none());
        let unknown: Vec<OsString> = ["--store", "/tmp/s", "--tier", "core"]
            .iter()
            .map(OsString::from)
            .collect();
        assert!(script_options(&unknown).is_err());
        let missing: Vec<OsString> = ["--store", "/tmp/s"].iter().map(OsString::from).collect();
        assert!(script_options(&missing).is_err());
        let dangling: Vec<OsString> = ["--store", "/tmp/s", "--file"]
            .iter()
            .map(OsString::from)
            .collect();
        assert!(script_options(&dangling).is_err());
    }

    #[test]
    fn an_oversized_envelope_keeps_the_summary_and_counts_the_dropped_replies() {
        // Review of the 1119 batch replay: an envelope over the budget printed a bare
        // LIMIT_EXCEEDED after every command had committed. The shrink keeps the summary
        // truthful instead: the oldest replies stay and the newest are counted.
        // A reply carries at most a 4 KiB string under the reply budget, so the fat line
        // stays under the per-string cap: the overflow must come from the whole
        // envelope, not from one string that could never encode.
        let fat = Json::text("x".repeat(3900));
        let line = |n: u64| {
            Json::object([
                ("exit", Json::uint(n)),
                ("reply", Json::object([("line", fat.clone())])),
            ])
        };
        let replies: Vec<Json> = (0..512u64).map(line).collect();
        let total = replies.len() as u64;
        let envelope = script_envelope(
            Json::object([
                ("outcome", Json::text("script_complete")),
                ("commands", Json::uint(total)),
                ("failed", Json::uint(0)),
                ("checks", crate::check_cmd::task_unknown("test")),
            ]),
            replies,
        );
        assert!(
            envelope.encode(&Limits::DEFAULT).is_ok(),
            "the shrunk envelope fits the budget"
        );
        let entries = match &envelope {
            Json::Object(entries) => entries.clone(),
            _ => Default::default(),
        };
        assert_eq!(entries.get("outcome"), Some(&Json::text("script_complete")));
        assert_eq!(entries.get("commands"), Some(&Json::uint(total)));
        assert_eq!(
            entries.get("checks"),
            Some(&crate::check_cmd::task_unknown("test"))
        );
        let omitted = envelope.get("replies_omitted").unwrap().unsigned().unwrap();
        assert!(omitted > 0, "the fat replies overflowed the budget");
        let kept_replies = match entries.get("replies") {
            Some(Json::Array(list)) => list.clone(),
            _ => Vec::new(),
        };
        assert_eq!(kept_replies.len() as u64 + omitted, total);
        assert!(!kept_replies.is_empty(), "the oldest replies stay");
        assert_eq!(kept_replies[0], line(0));
    }
}
