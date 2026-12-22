// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The control options of a dispatched command: `--timeout-ms` and `--cancel-after-ms` (`#852`).
//!
//! A command runs several layer-engine operations, and each ran under a fixed one-minute
//! deadline, so a store of about 700 elements could no longer be written, or read on a slow
//! machine. The seam every command goes through (`dispatch`) takes the two options out of the
//! line here, before the adapter sees it, installs the budget they ask for, and names the
//! deadline in the reply of a command the deadline cancelled. Without the options nothing
//! changes: every operation keeps its minute. The adapters keep their own option lists.

use beamcraft_commands::registry::{self, CONTROL_OPTIONS};
use beamcraft_json::Json;
use beamcraft_layer_engine::Cancellation;
use beamcraft_model::error::ErrorCode;
use session::Refusal;
use session::pipeline::{self, DEFAULT_OPERATION_BUDGET, OperationBudget};
use std::ffi::OsString;
use std::time::{Duration, Instant};

/// The largest value `--timeout-ms` and `--cancel-after-ms` take, in milliseconds: the bounds
/// of the store-level commands, and the largest deadline the layer engine admits.
const MAX_MS: u64 = 120_000;

/// The text the layer engine answers for a cancellation and for an expired deadline alike.
const ENGINE_CANCELLED: &str = "request cancelled or deadline expired";

fn invalid(message: &'static str) -> Refusal {
    Refusal::new(ErrorCode::InvalidArgument, message)
}

/// The control options of one dispatched command line.
pub(crate) struct CommandControl {
    /// The line the adapter sees: the command word and every option but the control ones.
    args: Vec<OsString>,
    /// The budget of each layer-engine operation of the command.
    budget: Duration,
    /// The delay after which the command is cancelled, when the line asked for one.
    cancel_after: Option<Duration>,
    /// When the line was taken, to tell a requested cancellation from the deadline.
    started: Instant,
    /// Whether the line named a control option.
    given: bool,
}

impl CommandControl {
    /// Takes the control options out of a dispatched command line. A command that takes none,
    /// an unregistered word or a line that names none comes back unchanged, with the default
    /// budget.
    pub(crate) fn take(args: &[OsString]) -> Result<Self, Refusal> {
        let Some((first, tail)) = args.split_first() else {
            return Ok(Self::unchanged(Vec::new()));
        };
        let command = first
            .to_str()
            .and_then(|word| registry::COMMANDS.iter().find(|c| c.name == word))
            .filter(|command| command.takes_control_options());
        let Some(command) = command else {
            return Ok(Self::unchanged(args.to_vec()));
        };
        // The options pair exactly as the adapters pair them: an option without a value stands
        // alone (the registry says which), every other one takes the next token.
        let valueless = |token: &str| {
            command
                .params
                .iter()
                .any(|p| p.name == token && p.value.is_empty())
        };
        let mut line = vec![first.clone()];
        let mut timeout = None;
        let mut cancel_after = None;
        let mut tokens = tail.iter();
        while let Some(token) = tokens.next() {
            let Some(text) = token.to_str() else {
                // Not text: the adapter refuses the line with its own message.
                line.push(token.clone());
                continue;
            };
            if valueless(text) {
                line.push(token.clone());
                continue;
            }
            let value = tokens.next();
            if CONTROL_OPTIONS.contains(&text) {
                // The first is the budget, the second the delay.
                let slot = if text == "--timeout-ms" {
                    &mut timeout
                } else {
                    &mut cancel_after
                };
                if slot.is_some() {
                    return Err(invalid("unknown or repeated option"));
                }
                *slot = Some(value.ok_or_else(|| invalid("options are KEY VALUE pairs"))?);
                continue;
            }
            line.push(token.clone());
            if let Some(value) = value {
                line.push(value.clone());
            }
        }
        let budget = match timeout {
            None => DEFAULT_OPERATION_BUDGET,
            Some(value) => millis(
                value,
                1,
                "--timeout-ms is malformed",
                "--timeout-ms is out of bounds",
            )?,
        };
        let cancel_after = match cancel_after {
            None => None,
            Some(value) => Some(millis(
                value,
                0,
                "--cancel-after-ms is malformed",
                "--cancel-after-ms is out of bounds",
            )?),
        };
        Ok(Self {
            given: timeout.is_some() || cancel_after.is_some(),
            args: line,
            budget,
            cancel_after,
            started: Instant::now(),
        })
    }

    fn unchanged(args: Vec<OsString>) -> Self {
        Self {
            args,
            budget: DEFAULT_OPERATION_BUDGET,
            cancel_after: None,
            started: Instant::now(),
            given: false,
        }
    }

    /// The line the adapter sees.
    pub(crate) fn args(&self) -> &[OsString] {
        &self.args
    }

    /// Installs the budget for the rest of the command: every layer-engine operation it runs
    /// from now on gets it, and the cancellation token fires after the requested delay. `None`
    /// when the line named no control option: the default needs no guard.
    pub(crate) fn install(&self) -> Option<OperationBudget> {
        if !self.given {
            return None;
        }
        let cancellation = Cancellation::default();
        if let Some(delay) = self.cancel_after {
            if delay.is_zero() {
                cancellation.cancel();
            } else {
                let token = cancellation.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(delay);
                    token.cancel();
                });
            }
        }
        Some(pipeline::set_operation_budget(self.budget, cancellation))
    }

    /// Names the deadline in the reply of a command it cancelled. The layer engine answers a
    /// cancellation and an expired deadline with the same text; once a requested cancellation
    /// is ruled out, the deadline is the only cause left. A reply with a text of its own stays.
    pub(crate) fn name_deadline(&self, mut json: Json) -> Json {
        let requested = self
            .cancel_after
            .is_some_and(|delay| self.started.elapsed() >= delay);
        if let Json::Object(entries) = &mut json
            && !requested
            && entries.get("code").and_then(|code| code.string().ok()) == Some("CANCELLED")
            && entries
                .get("message")
                .and_then(|message| message.string().ok())
                == Some(ENGINE_CANCELLED)
        {
            let ms = u64::try_from(self.budget.as_millis()).unwrap_or(u64::MAX);
            let message = if ms >= MAX_MS {
                format!(
                    "a layer-engine operation exceeded its {ms} ms deadline (--timeout-ms is at its maximum)"
                )
            } else {
                format!(
                    "a layer-engine operation exceeded its {ms} ms deadline; raise it with --timeout-ms (at most {MAX_MS})"
                )
            };
            entries.insert("message".to_owned(), Json::text(message));
        }
        json
    }
}

/// The duration of a control option value: whole milliseconds in `low..=MAX_MS`.
fn millis(
    value: &OsString,
    low: u64,
    malformed: &'static str,
    out_of_bounds: &'static str,
) -> Result<Duration, Refusal> {
    let ms = value
        .to_str()
        .and_then(|text| text.parse::<u64>().ok())
        .ok_or_else(|| invalid(malformed))?;
    if (low..=MAX_MS).contains(&ms) {
        Ok(Duration::from_millis(ms))
    } else {
        Err(invalid(out_of_bounds))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn texts(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn text(json: &Json, key: &str) -> String {
        json.get(key).unwrap().string().unwrap().to_owned()
    }

    fn reply(code: &str, message: &str) -> Json {
        Json::object([("code", Json::text(code)), ("message", Json::text(message))])
    }

    #[test]
    fn a_line_without_control_options_comes_back_unchanged() {
        for line in [
            &["create-member", "--store", "/s", "--timeout-ms-x", "5"][..],
            &["put-blob", "--store", "/s", "--timeout-ms", "5"][..],
            &["session", "--timeout-ms", "5"][..],
            &["no-such-command", "--timeout-ms", "5"][..],
        ] {
            let control = CommandControl::take(&os(line)).unwrap();
            assert_eq!(texts(control.args()), line, "{line:?}");
            assert_eq!(control.budget, DEFAULT_OPERATION_BUDGET);
            assert!(control.install().is_none(), "{line:?}");
        }
    }

    #[test]
    fn the_control_options_are_taken_out_wherever_they_stand() {
        let control = CommandControl::take(&os(&[
            "array-linear",
            "--timeout-ms",
            "120000",
            "--store",
            "/s",
            "--cancel-after-ms",
            "0",
            "--count",
            "3",
        ]))
        .unwrap();
        assert_eq!(
            texts(control.args()),
            ["array-linear", "--store", "/s", "--count", "3"]
        );
        assert_eq!(control.budget, Duration::from_secs(120));
        assert_eq!(control.cancel_after, Some(Duration::ZERO));
        // Only a delay: the budget stays the default and the token still fires.
        let delay =
            CommandControl::take(&os(&["array-linear", "--cancel-after-ms", "250"])).unwrap();
        assert_eq!(delay.budget, DEFAULT_OPERATION_BUDGET);
        assert_eq!(delay.cancel_after, Some(Duration::from_millis(250)));
    }

    #[test]
    fn an_option_value_that_reads_like_a_control_option_stays_a_value() {
        // `--name --timeout-ms` names the element `--timeout-ms`: the adapter keeps the pair.
        let control = CommandControl::take(&os(&[
            "create-member",
            "--name",
            "--timeout-ms",
            "--store",
            "/s",
        ]))
        .unwrap();
        assert_eq!(
            texts(control.args()),
            ["create-member", "--name", "--timeout-ms", "--store", "/s"]
        );
        assert_eq!(control.budget, DEFAULT_OPERATION_BUDGET);
    }

    #[test]
    fn an_option_without_a_value_shifts_nothing() {
        // `create-project --here` takes no value, so the next token is an option again.
        let control =
            CommandControl::take(&os(&["create-project", "--here", "--timeout-ms", "90000"]))
                .unwrap();
        assert_eq!(texts(control.args()), ["create-project", "--here"]);
        assert_eq!(control.budget, Duration::from_secs(90));
    }

    #[test]
    fn malformed_out_of_bounds_and_repeated_control_options_are_refused() {
        for (line, message) in [
            (
                &["create-member", "--timeout-ms", "x"][..],
                "--timeout-ms is malformed",
            ),
            (
                &["create-member", "--timeout-ms", "0"][..],
                "--timeout-ms is out of bounds",
            ),
            (
                &["create-member", "--timeout-ms", "120001"][..],
                "--timeout-ms is out of bounds",
            ),
            (
                &["create-member", "--cancel-after-ms", "-1"][..],
                "--cancel-after-ms is malformed",
            ),
            (
                &["create-member", "--cancel-after-ms", "120001"][..],
                "--cancel-after-ms is out of bounds",
            ),
            (
                &["create-member", "--timeout-ms", "5", "--timeout-ms", "6"][..],
                "unknown or repeated option",
            ),
            (
                &[
                    "create-member",
                    "--cancel-after-ms",
                    "5",
                    "--cancel-after-ms",
                    "6",
                ][..],
                "unknown or repeated option",
            ),
            (
                &["create-member", "--store", "/s", "--timeout-ms"][..],
                "options are KEY VALUE pairs",
            ),
        ] {
            let refusal = CommandControl::take(&os(line)).err().expect("refused");
            assert_eq!(
                (refusal.code, refusal.message),
                (ErrorCode::InvalidArgument, message),
                "{line:?}"
            );
        }
        for ms in ["0", "120000"] {
            assert!(
                CommandControl::take(&os(&["create-member", "--cancel-after-ms", ms])).is_ok(),
                "{ms}"
            );
        }
        for ms in ["1", "120000"] {
            assert!(
                CommandControl::take(&os(&["create-member", "--timeout-ms", ms])).is_ok(),
                "{ms}"
            );
        }
    }

    #[test]
    fn an_installed_budget_is_what_the_layer_engine_operations_get() {
        assert_eq!(
            Duration::from_millis(MAX_MS),
            pipeline::MAX_OPERATION_BUDGET
        );
        let control =
            CommandControl::take(&os(&["create-member", "--timeout-ms", "120000"])).unwrap();
        let left = || {
            pipeline::control()
                .deadline
                .saturating_duration_since(Instant::now())
        };
        let guard = control.install().expect("a guard");
        assert!(left() > DEFAULT_OPERATION_BUDGET);
        drop(guard);
        assert!(left() <= DEFAULT_OPERATION_BUDGET);
        // The two literals the seam reads are the registry's control options.
        assert_eq!(CONTROL_OPTIONS, ["--timeout-ms", "--cancel-after-ms"]);
    }

    #[test]
    fn a_deadline_cancellation_names_its_budget_and_what_to_raise() {
        let default = CommandControl::take(&os(&["create-member", "--store", "/s"])).unwrap();
        let named = default.name_deadline(reply("CANCELLED", ENGINE_CANCELLED));
        assert_eq!(
            text(&named, "message"),
            "a layer-engine operation exceeded its 60000 ms deadline; raise it with \
             --timeout-ms (at most 120000)"
        );
        // Another text is already specific, and another code is no cancellation: both stay.
        assert_eq!(
            default.name_deadline(reply("CANCELLED", "compaction interrupted")),
            reply("CANCELLED", "compaction interrupted")
        );
        assert_eq!(
            default.name_deadline(reply("INVALID_ARGUMENT", ENGINE_CANCELLED)),
            reply("INVALID_ARGUMENT", ENGINE_CANCELLED)
        );
        // At the maximum there is nothing left to raise.
        let maximum =
            CommandControl::take(&os(&["create-member", "--timeout-ms", "120000"])).unwrap();
        assert_eq!(
            text(
                &maximum.name_deadline(reply("CANCELLED", ENGINE_CANCELLED)),
                "message"
            ),
            "a layer-engine operation exceeded its 120000 ms deadline \
             (--timeout-ms is at its maximum)"
        );
    }

    #[test]
    fn a_requested_cancellation_keeps_the_engine_text() {
        let at_once =
            CommandControl::take(&os(&["create-member", "--cancel-after-ms", "0"])).unwrap();
        assert_eq!(
            at_once.name_deadline(reply("CANCELLED", ENGINE_CANCELLED)),
            reply("CANCELLED", ENGINE_CANCELLED)
        );
        // The option read, but its delay has not passed: the deadline is the cause left.
        let later =
            CommandControl::take(&os(&["create-member", "--cancel-after-ms", "120000"])).unwrap();
        assert_ne!(
            later.name_deadline(reply("CANCELLED", ENGINE_CANCELLED)),
            reply("CANCELLED", ENGINE_CANCELLED)
        );
    }
}
