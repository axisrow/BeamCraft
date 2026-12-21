// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Shared JSON result envelope for commands using the standard store-command contract.

use beamcraft_commands::registry;
use beamcraft_json::Json;
use beamcraft_model::error::ErrorCode;
use session::Refusal;

type Run<T> = Result<T, Refusal>;

/// Whether the named command changes persistent state: only such a command's success means
/// "landed" when its reply exceeds the output budget.
pub(crate) fn write_word(word: Option<&str>) -> bool {
    word.is_some_and(|word| {
        registry::COMMANDS
            .iter()
            .find(|entry| entry.name == word)
            .is_some_and(|entry| entry.access == registry::Access::Write)
    })
}

/// Whether a successful session line's write has landed when its reply exceeds the output
/// budget: a write outside a batch, or the batch commit itself. A drafted command has
/// landed nowhere until its batch commits — the session abandons the draft at EOF, so its
/// over-budget line must keep the rejected wording (a false `committed` here would make a
/// client trust a revision that is about to vanish). A false answer for the commit itself
/// would silently revert the fix (issue 865).
pub(crate) fn session_write_landed(word: Option<&str>, exit: u8, batch_was_open: bool) -> bool {
    exit == 0 && (!batch_was_open || word == Some("batch-commit")) && write_word(word)
}

/// What a print site writes instead of a reply that does not fit the shared JSON encoder
/// budgets (1 MiB of text, 65 536 tokens of scratch): the `code` any other refusal carries
/// plus one message naming the budget, so the client learns why the reply is empty. One
/// constant keeps the one-process, session and framed replies identical.
pub(crate) const REPLY_OVER_BUDGET_LINE: &str = "{\"outcome\":\"rejected\",\"code\":\"LIMIT_EXCEEDED\",\"message\":\"the reply exceeds the output budget\"}";

/// The fallback line of a reply that does not fit, and the exit code to leave the process
/// with. A write whose run succeeded has landed: the store holds its revision before any
/// reply is printed, so the line says `committed` and the process exits 0 — reporting such
/// a write as rejected (the old fixed line) sent clients into retries that created the
/// element twice (issue 865). The line carries the ids it can read off the reply it
/// replaces, so `inspect-revision-outcome --op-id` is directly actionable. Everything that
/// did not land — a read above its reply size, a refusal — keeps the old line and exit 2.
pub(crate) fn over_budget_reply(reply: &Json, landed: bool) -> (String, u8) {
    if !landed {
        return (REPLY_OVER_BUDGET_LINE.to_owned(), 2);
    }
    let revision = reply.get("revision").ok();
    let field = |key: &str| -> Json {
        revision
            .and_then(|r| r.get(key).ok())
            .cloned()
            .unwrap_or(Json::Null)
    };
    let line = Json::object([
        ("outcome", Json::text("committed")),
        ("code", Json::text("LIMIT_EXCEEDED")),
        (
            "message",
            Json::text(
                "the write landed; its reply exceeds the output budget, \
                 inspect-revision-outcome --op-id resolves it",
            ),
        ),
        (
            "op_id",
            reply.get("op_id").ok().cloned().unwrap_or(Json::Null),
        ),
        ("revision_id", field("revision_id")),
        ("sequence", field("sequence")),
    ]);
    match line.encode(&beamcraft_json::Limits::DEFAULT) {
        Ok(bytes) => (String::from_utf8_lossy(&bytes).into_owned(), 0),
        // The line is five short fields and cannot exceed the budget; the arm exists so no
        // path panics. It keeps the honest outcome and drops only the ids.
        Err(_) => (
            "{\"outcome\":\"committed\",\"code\":\"LIMIT_EXCEEDED\",\"message\":\"the write \
             landed; its reply exceeds the output budget\"}"
                .to_owned(),
            0,
        ),
    }
}

/// The shared result shape of the store commands: the JSON object and the exit code (0 success,
/// 2 rejection, 3 backend unavailable, 4 outcome unknown).
pub(crate) fn report(result: Run<Json>) -> (Json, u8) {
    report_with(result, Vec::new())
}

/// [`report`] with the `diagnostics` array of a rejection filled in (the candidates of an
/// ambiguous name, or the F10 domain finding of a ruled rejection).
pub(crate) fn report_with(result: Run<Json>, mut diagnostics: Vec<Json>) -> (Json, u8) {
    match result {
        Ok(json) => (json, 0),
        Err(e) => {
            // A rejection carrying an F10 rule id reaches the client as a domain finding.
            diagnostics.extend(crate::plate_cmd::domain_diagnostics(&e));
            (
                Json::object([
                    (
                        "outcome",
                        Json::text(if e.code == ErrorCode::OutcomeUnknown {
                            "outcome_unknown"
                        } else {
                            "rejected"
                        }),
                    ),
                    ("code", Json::text(e.code.as_str())),
                    ("message", Json::text(e.message)),
                    ("observed_context", Json::Null),
                    ("diagnostics", Json::Array(diagnostics)),
                ]),
                match e.code {
                    ErrorCode::OutcomeUnknown => 4,
                    ErrorCode::BackendUnavailable => 3,
                    _ => 2,
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beamcraft_host::storage::BlobStore;
    use beamcraft_json::Limits;
    use std::collections::BTreeMap;

    /// A store of this test process under the package's `target` (the pattern of the
    /// `revision.rs` unit tests), removed when dropped.
    struct Store(std::path::PathBuf);

    impl Store {
        fn new(label: &str) -> Self {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("landed-write-unit")
                .join(format!("{}-{label}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn root(&self) -> String {
            self.0.to_str().unwrap().to_owned()
        }
    }

    impl Drop for Store {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Repeats in place the first `layers` list below `value` — the list a write reply
    /// carries for its revision, wherever that reply keeps it — often enough to pass the
    /// reply token budget (9 tokens per layer entry, 65 536 in all). Answers whether a list
    /// was found.
    fn grow_layers(value: &mut Json) -> bool {
        match value {
            Json::Object(entries) => {
                if let Some(Json::Array(layers)) = entries.get_mut("layers") {
                    assert!(!layers.is_empty(), "the revision lists its layers");
                    let first = layers.clone();
                    for _ in 0..8_191 {
                        layers.extend(first.iter().cloned());
                    }
                    return true;
                }
                entries.values_mut().any(grow_layers)
            }
            Json::Array(items) => items.iter_mut().any(grow_layers),
            _ => false,
        }
    }

    /// The one answer of a session line.
    fn one_answer(answers: &[(Json, u8)]) -> (Json, u8) {
        match answers {
            [(reply, exit)] => (reply.clone(), *exit),
            other => panic!("one answer per line, got {other:?}"),
        }
    }

    fn line(tokens: &[&str]) -> Vec<String> {
        tokens.iter().map(|token| (*token).to_owned()).collect()
    }

    /// The line that replaces `reply` at the reply wall: the write landed, so the line says
    /// committed with exit 0, carries the ids of the write it replaces and names an
    /// operation the store resolves to that write.
    fn assert_landed_at_the_wall(reply: &Json, landed: bool, blobs: &BlobStore) {
        assert!(
            reply.encode(&Limits::DEFAULT).is_ok(),
            "the small store's reply fits: {reply:?}"
        );
        let mut walled = reply.clone();
        assert!(
            grow_layers(&mut walled),
            "a write reply lists the layers of its revision: {reply:?}"
        );
        assert!(walled.encode(&Limits::DEFAULT).is_err());
        let (line, exit) = over_budget_reply(&walled, landed);
        assert_eq!(exit, 0);
        let line = beamcraft_json::decode(line.as_bytes(), &Limits::DEFAULT).unwrap();
        assert_eq!(line.get("outcome").unwrap(), &Json::text("committed"));
        assert_eq!(line.get("code").unwrap(), &Json::text("LIMIT_EXCEEDED"));
        let revision = reply.get("revision").unwrap();
        for (key, expected) in [
            ("op_id", reply.get("op_id").ok()),
            ("revision_id", revision.get("revision_id").ok()),
            ("sequence", revision.get("sequence").ok()),
        ] {
            let expected = expected
                .filter(|expected| **expected != Json::Null)
                .unwrap_or_else(|| panic!("the real reply carries {key}: {reply:?}"));
            assert_eq!(line.get(key).unwrap(), expected, "{key}");
        }
        let op = line.get("op_id").unwrap().string().unwrap();
        let resolved = crate::revision::outcome(blobs, &BTreeMap::from([("--op-id", op)])).unwrap();
        assert_eq!(
            resolved.get("outcome").unwrap(),
            &Json::text("outcome_committed")
        );
        assert_eq!(
            resolved.get("revision_id").unwrap(),
            line.get("revision_id").unwrap()
        );
        assert_eq!(
            resolved.get("sequence").unwrap(),
            line.get("sequence").unwrap()
        );
    }

    #[test]
    fn every_error_code_keeps_its_outcome_and_process_status() {
        for code in ErrorCode::ALL {
            let (json, exit) = report(Err(Refusal {
                rule_id: None,
                code,
                message: "command-specific message",
            }));
            let (outcome, expected_exit) = match code {
                ErrorCode::OutcomeUnknown => ("outcome_unknown", 4),
                ErrorCode::BackendUnavailable => ("rejected", 3),
                _ => ("rejected", 2),
            };
            assert_eq!(exit, expected_exit);
            let expected = Json::object([
                ("outcome", Json::text(outcome)),
                ("code", Json::text(code.as_str())),
                ("message", Json::text("command-specific message")),
                ("observed_context", Json::Null),
                ("diagnostics", Json::Array(Vec::new())),
            ]);
            assert_eq!(json, expected);
        }
    }

    #[test]
    fn supplied_diagnostics_survive_reporting_and_encoding() {
        let diagnostics = vec![Json::object([("candidate", Json::text("original value"))])];
        let (json, exit) = report_with(
            Err(Refusal {
                rule_id: None,
                code: ErrorCode::InvalidArgument,
                message: "ambiguous name",
            }),
            diagnostics.clone(),
        );
        assert_eq!(exit, 2);
        let encoded = json.encode(&beamcraft_json::Limits::DEFAULT).unwrap();
        let decoded = beamcraft_json::decode(&encoded, &beamcraft_json::Limits::DEFAULT).unwrap();
        assert_eq!(
            decoded.get("diagnostics").unwrap(),
            &Json::Array(diagnostics)
        );
    }

    #[test]
    fn success_is_returned_without_an_envelope() {
        let value = Json::object([("outcome", Json::text("command-specific success"))]);
        assert_eq!(report(Ok(value.clone())), (value, 0));
    }

    #[test]
    fn a_reply_over_the_encoder_budget_refuses_with_a_message() {
        // One byte over the 1 MiB text budget already fails to encode; the fallback line that
        // replaces such a reply decodes and names the budget instead of leaving a bare code.
        let oversized = Json::text("x".repeat(beamcraft_json::Limits::DEFAULT.bytes + 1));
        assert!(oversized.encode(&beamcraft_json::Limits::DEFAULT).is_err());
        let decoded = beamcraft_json::decode(
            REPLY_OVER_BUDGET_LINE.as_bytes(),
            &beamcraft_json::Limits::DEFAULT,
        )
        .unwrap();
        assert_eq!(decoded.get("code").unwrap(), &Json::text("LIMIT_EXCEEDED"));
        assert_eq!(
            decoded.get("message").unwrap(),
            &Json::text("the reply exceeds the output budget")
        );
    }

    /// A write reply the encoder refuses: the shape a committed create carries at the
    /// reply wall (the revision with its ids), issue 865.
    fn committed_reply() -> Json {
        Json::object([
            ("outcome", Json::text("created")),
            ("op_id", Json::text("0199aaaa-0000-7000-8000-000000000001")),
            (
                "revision",
                Json::object([
                    (
                        "revision_id",
                        Json::text("0199aaaa-0000-7000-8000-000000000002"),
                    ),
                    ("sequence", Json::text("282")),
                ]),
            ),
        ])
    }

    #[test]
    fn a_landed_write_over_the_budget_is_reported_committed_with_its_ids() {
        let (line, exit) = over_budget_reply(&committed_reply(), true);
        assert_eq!(exit, 0, "a landed write is a success, not a rejection");
        let decoded =
            beamcraft_json::decode(line.as_bytes(), &beamcraft_json::Limits::DEFAULT).unwrap();
        assert_eq!(decoded.get("outcome").unwrap(), &Json::text("committed"));
        assert_eq!(decoded.get("code").unwrap(), &Json::text("LIMIT_EXCEEDED"));
        assert_eq!(
            decoded.get("op_id").unwrap(),
            &Json::text("0199aaaa-0000-7000-8000-000000000001")
        );
        assert_eq!(
            decoded.get("revision_id").unwrap(),
            &Json::text("0199aaaa-0000-7000-8000-000000000002")
        );
        assert_eq!(decoded.get("sequence").unwrap(), &Json::text("282"));
    }

    #[test]
    fn a_write_reply_without_ids_stays_honest_over_the_budget() {
        let (line, exit) =
            over_budget_reply(&Json::object([("outcome", Json::text("created"))]), true);
        assert_eq!(exit, 0);
        let decoded =
            beamcraft_json::decode(line.as_bytes(), &beamcraft_json::Limits::DEFAULT).unwrap();
        assert_eq!(decoded.get("outcome").unwrap(), &Json::text("committed"));
        assert_eq!(decoded.get("op_id").unwrap(), &Json::Null);
        assert_eq!(decoded.get("revision_id").unwrap(), &Json::Null);
        assert_eq!(decoded.get("sequence").unwrap(), &Json::Null);
    }

    #[test]
    fn a_reply_over_the_budget_that_did_not_land_keeps_the_rejected_line() {
        // A read above its reply size, and a refusal: nothing landed, so the answer and
        // the exit stay as they were before the effect-aware fallback (issue 865 fixes
        // only the landed write).
        for reply in [Json::Null, Json::Null, committed_reply()] {
            let (line, exit) = over_budget_reply(&reply, false);
            assert_eq!(line, REPLY_OVER_BUDGET_LINE);
            assert_eq!(exit, 2);
        }
    }

    #[test]
    fn write_word_answers_by_the_registry_access() {
        // The truth table the landed decision rests on: one write of each shape, one read,
        // the session bracket words, and the absent word.
        for word in ["create-member", "update-element", "batch-commit"] {
            assert!(write_word(Some(word)), "{word} is a registry write");
        }
        for word in [
            "inspect-elements",
            "open-revision",
            "batch-open",
            "batch-abort",
        ] {
            assert!(!write_word(Some(word)), "{word} is not a registry write");
        }
        assert!(!write_word(None));
        assert!(!write_word(Some("no-such-command")));
    }

    #[test]
    fn a_session_write_lands_only_outside_a_draft_or_at_the_commit() {
        // The full table of the session's landed decision: a drafted write (batch open,
        // the command is not the commit) has landed nowhere and must keep the rejected
        // line — the session abandons its draft at EOF. The commit itself lands, writes
        // outside a batch land, refusals and reads never do.
        assert!(!session_write_landed(Some("create-member"), 0, true));
        assert!(session_write_landed(Some("batch-commit"), 0, true));
        assert!(session_write_landed(Some("create-member"), 0, false));
        assert!(!session_write_landed(Some("create-member"), 2, true));
        assert!(!session_write_landed(Some("create-member"), 2, false));
        assert!(!session_write_landed(Some("inspect-elements"), 0, true));
        assert!(!session_write_landed(Some("inspect-elements"), 0, false));
        assert!(!session_write_landed(Some("batch-commit"), 2, true));
        assert!(!session_write_landed(None, 0, false));
    }

    /// The landed line against real replies. Three writes of one small store — the
    /// one-process shape, a session write outside any batch and the commit of a session
    /// batch — run in-process through the dispatch the CLI and the session use. Each reply
    /// is grown to the reply wall the way a store grows it (its layer list), and the line
    /// that replaces it must say committed, carry the ids of the write it replaces and
    /// name an operation `inspect-revision-outcome` resolves: a client that reads the line
    /// can tell a landed write from a refused one (issue 865). The tests above pin the
    /// function on a hand-written shape; this one pins where real replies keep the ids.
    #[test]
    fn real_landed_writes_answer_committed_with_resolvable_ids_at_the_wall() {
        use beamcraft_host::revision::RevisionStore;
        use std::ffi::OsString;

        steel::layer::install();
        let store = Store::new("wall");
        let blobs = BlobStore::new(&store.0).unwrap();
        let plate = ["--thickness", "10", "--width", "100", "--length", "50"];
        let at = |x: &str| format!("{x},0,0");

        // The one-process shape, through the dispatch `main` prints for a one-shot command.
        // Its print site decides `landed` from the registry word and the exit (`main.rs`).
        let word = OsString::from("create-plate");
        let mut args = vec![
            word.clone(),
            OsString::from("--store"),
            OsString::from(store.root()),
        ];
        args.extend(plate.iter().map(|token| OsString::from(*token)));
        args.extend([OsString::from("--translation"), OsString::from(at("0"))]);
        let (reply, exit) = crate::dispatch(registry::route(&word), &args);
        assert_eq!(exit, 0, "{reply:?}");
        assert_landed_at_the_wall(&reply, true, &blobs);

        // The session: a write outside any batch, then a batch whose commit lands. A session
        // line names the session's own store, as every command line does.
        let revisions = RevisionStore::new(blobs.clone());
        let mut session = crate::session_cmd::Session::new(&revisions, store.root());
        let session_plate = |x: &str| {
            let mut tokens = line(&["create-plate", "--store"]);
            tokens.push(store.root());
            tokens.extend(plate.iter().map(|token| (*token).to_owned()));
            let at = at(x);
            tokens.extend(line(&["--translation", at.as_str()]));
            tokens
        };
        let (reply, exit) = one_answer(&session.run_line(session_plate("1000")));
        assert_eq!(exit, 0, "{reply:?}");
        assert!(session_write_landed(Some("create-plate"), exit, false));
        assert_landed_at_the_wall(&reply, true, &blobs);

        assert_eq!(one_answer(&session.run_line(line(&["batch-open"]))).1, 0);
        let (drafted, exit) = one_answer(&session.run_line(session_plate("2000")));
        assert_eq!(exit, 0, "{drafted:?}");
        // The drafted write has landed nowhere yet, so its line keeps the rejected wording.
        assert!(!session_write_landed(Some("create-plate"), exit, true));
        let (reply, exit) = one_answer(&session.run_line(line(&["batch-commit"])));
        assert_eq!(exit, 0, "{reply:?}");
        assert!(session_write_landed(Some("batch-commit"), exit, true));
        assert_landed_at_the_wall(&reply, true, &blobs);
    }
}
