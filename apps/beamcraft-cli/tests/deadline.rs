// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, MPL-2.0.

//! The control options of the modelling commands end to end (`#852`): `--timeout-ms` and
//! `--cancel-after-ms` are options of the command in the one-process CLI, a deadline names
//! itself in the reply and leaves the store as it was, and the bounds are those of the
//! store-level commands. The real store that needed more than a minute is evidence on the
//! issue, not a test: the suite allows 120 s per test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::support::{self, at, text};
use beamcraft_json::{Json, Limits};
use std::process::Command;

/// What the deadline of the smallest budget is called in the reply.
const NAMED: &str = "a layer-engine operation exceeded its 1 ms deadline; raise it with \
                     --timeout-ms (at most 120000)";

struct Fixture {
    shared: support::StoreFixture,
    /// The plate every probe arrays.
    plate: String,
}

impl Fixture {
    /// A store with one plate.
    fn new() -> Self {
        let mut fixture = Self {
            shared: support::StoreFixture::new("deadline-tests"),
            plate: String::new(),
        };
        let store = fixture.store();
        let created = fixture.run(&[
            "create-plate",
            "--store",
            &store,
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
        ]);
        assert_eq!(created.0, 0, "{:?}", created.1);
        fixture.plate = text(at(&created.1, &["plate"]), "element_id");
        fixture
    }

    fn store(&self) -> String {
        self.shared.root.join("store").to_str().unwrap().to_owned()
    }

    fn run(&self, args: &[&str]) -> (i32, Json) {
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args(args)
            .env("BEAMCRAFT_CONFIG_DIR", support::process_config_dir())
            .output()
            .unwrap();
        let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
        (output.status.code().unwrap(), body)
    }

    /// `array-linear` over the plate, under the control options of `control`.
    fn array(&self, control: &[&str]) -> (i32, Json) {
        let store = self.store();
        let mut args = vec![
            "array-linear",
            "--store",
            &store,
            "--id",
            &self.plate,
            "--count",
            "3",
            "--direction",
            "1,0,0",
            "--spacing",
            "1500",
        ];
        args.extend_from_slice(control);
        self.run(&args)
    }

    /// The head-log sequence the store is at.
    fn sequence(&self) -> String {
        text(
            &self.run(&["open-revision", "--store", &self.store()]).1,
            "sequence",
        )
    }
}

#[test]
fn a_modelling_command_takes_the_control_options_and_runs_under_a_larger_budget() {
    let fixture = Fixture::new();
    let before = fixture.sequence();
    let (code, arrayed) = fixture.array(&["--timeout-ms", "120000", "--cancel-after-ms", "120000"]);
    assert_eq!(code, 0, "{arrayed:?}");
    assert_eq!(text(&arrayed, "outcome"), "element_arrayed");
    assert_eq!(at(&arrayed, &["elements"]).array().unwrap().len(), 3);
    // The write happened: the store is one revision further.
    assert_ne!(fixture.sequence(), before);
}

#[test]
fn a_deadline_cancels_the_whole_command_and_names_itself() {
    let fixture = Fixture::new();
    let before = fixture.sequence();
    let (code, refused) = fixture.array(&["--timeout-ms", "1"]);
    assert_eq!(code, 2, "{refused:?}");
    assert_eq!(text(&refused, "code"), "CANCELLED");
    assert_eq!(text(&refused, "message"), NAMED);
    assert_eq!(fixture.sequence(), before, "nothing is left half-written");
}

#[test]
fn a_requested_cancellation_keeps_its_text_and_the_bounds_are_the_store_level_ones() {
    let fixture = Fixture::new();
    let before = fixture.sequence();
    let (code, refused) = fixture.array(&["--cancel-after-ms", "0"]);
    assert_eq!(
        (code, text(&refused, "code"), text(&refused, "message")),
        (
            2,
            "CANCELLED".to_owned(),
            "request cancelled or deadline expired".to_owned()
        )
    );
    for (control, message) in [
        (&["--timeout-ms", "0"][..], "--timeout-ms is out of bounds"),
        (
            &["--timeout-ms", "120001"][..],
            "--timeout-ms is out of bounds",
        ),
        (&["--timeout-ms", "x"][..], "--timeout-ms is malformed"),
        (
            &["--cancel-after-ms", "120001"][..],
            "--cancel-after-ms is out of bounds",
        ),
        (
            &["--timeout-ms", "5", "--timeout-ms", "6"][..],
            "unknown or repeated option",
        ),
    ] {
        let (code, refused) = fixture.array(control);
        assert_eq!(
            (code, text(&refused, "code"), text(&refused, "message")),
            (2, "INVALID_ARGUMENT".to_owned(), message.to_owned()),
            "{control:?}"
        );
    }
    assert_eq!(fixture.sequence(), before);
}

#[test]
fn an_option_without_a_value_does_not_hide_the_control_options() {
    // `create-project --here` and the history flags take no value, so the option after one is
    // an option again: the malformed budget is refused before anything else runs.
    let dir = support::process_config_dir();
    for args in [
        vec!["create-project", "--here", "--timeout-ms", "x"],
        vec!["compact-history", "--dry-run", "--timeout-ms", "x"],
        vec!["compact-history", "--yes", "--cancel-after-ms", "x"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args(&args)
            .current_dir(&dir)
            .env("BEAMCRAFT_CONFIG_DIR", &dir)
            .output()
            .unwrap();
        let refused = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let malformed = args
            .iter()
            .find(|token| token.starts_with("--timeout") || token.starts_with("--cancel"))
            .copied()
            .unwrap();
        assert_eq!(
            text(&refused, "message"),
            format!("{malformed} is malformed"),
            "{args:?}"
        );
    }
}

#[test]
fn the_help_of_a_modelling_family_states_the_control_options() {
    for word in ["create-member", "array-linear", "inspect-elements"] {
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args([word, "--help"])
            .output()
            .unwrap();
        let book = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(0), "{word}");
        assert!(
            book.contains("Control: [--timeout-ms 1..120000] [--cancel-after-ms 0..120000]")
                && book.contains("default 60000"),
            "{word}: {book}"
        );
    }
}
