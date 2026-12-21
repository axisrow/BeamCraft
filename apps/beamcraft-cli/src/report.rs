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
}
