// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original test models built from the numbers the owner's reference clip
// shows, MPL-2.0.

//! Issue #962: the reference clip of issue #946 against the real `beamcraft` binary, leg by leg.
//!
//! Every number below was read from the owner-supplied clip at a named frame. The clip runs at
//! 60 fps, so frame `n` is at `n / 60` seconds. A test asserts what the clip shows. Where
//! BeamCraft answers something else today, the comment at the assertion gives both values and
//! the test pins the other answer only where a later step depends on it. No image of the clip
//! is committed (`AGENTS.md` §1.1).
//!
//! - `model`: "Model in clicks", frames 330 to 990: the part list and the copy dialog.
//! - `end_plates`: "Connections in one click" and "Edit a connection", frames 1320 to 3120:
//!   the two end plates on library rafters.
//!
//! The gauge and row edits of the edited plate are the matrix of #961, and the drawing refresh
//! after them is #969; neither is repeated here.

// Test-only setup code fails the calling test on any setup error.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod end_plates;
mod model;

use beamcraft_json::Json;

use crate::support::{Scripted, StoreFixture, list, text};

/// The European libraries of the repository: EN 10365 sections, EN 10025 steel, DIN bolts.
const PROFILES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/europe/profiles-en-10365.usda"
);
const MATERIALS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/europe/materials-en-10025.usda"
);
const FASTENERS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/europe/din-fasteners.usda"
);
/// Every part of the clip is S355J2 (frames 330, 990, 1020, 1320 and 1980).
const STEEL: &str = "S355J2";

/// One store, one real process per command.
struct Demo {
    shared: StoreFixture,
}

impl Demo {
    fn new() -> Self {
        Self {
            shared: StoreFixture::new("video1-tests"),
        }
    }

    /// The root store of the fixture.
    fn store(&self) -> String {
        self.shared.root.join("store").to_str().unwrap().to_owned()
    }

    /// One accepted command over the store and its reply.
    fn ok(&self, command: &str, args: &[&str]) -> Json {
        self.ok_in(&self.store(), command, args)
    }

    /// The same over another store of the fixture, such as its workspace.
    fn ok_in(&self, store: &str, command: &str, args: &[&str]) -> Json {
        let (code, body) = StoreFixture::run_in(store, command, args);
        assert_eq!(code, 0, "{command}: {body:?}");
        body
    }

    /// One refused command and its typed code.
    fn refused_in(&self, store: &str, command: &str, args: &[&str]) -> String {
        let (code, body) = StoreFixture::run_in(store, command, args);
        assert_eq!(code, 2, "{command}: {body:?}");
        text(&body, "code")
    }

    /// Pins one library definition and returns its digest.
    fn define(&self, command: &str, option: &str, file: &str, designation: &str) -> String {
        let reply = self.ok(command, &[option, file, "--designation", designation]);
        text(reply.get("definition").unwrap(), "digest")
    }

    /// The members of a store's head as `inspect-elements` lists them.
    fn members(&self, store: &str) -> Vec<Json> {
        let inspected = self.ok_in(store, "inspect-elements", &[]);
        list(&inspected, "members").to_vec()
    }
}

/// One line of a script file: the words of a command, over `store`.
fn line(store: &str, words: &str) -> Json {
    Json::Array(
        words
            .split_whitespace()
            .chain(["--store", store])
            .map(Json::text)
            .collect(),
    )
}

/// One command for `script_lines`: the words carry their own `--store`.
fn scripted(words: &str) -> Scripted {
    Scripted::ok(&words.split_whitespace().collect::<Vec<_>>())
}

/// The string values of an array.
fn strings(json: &Json, key: &str) -> Vec<String> {
    list(json, key)
        .iter()
        .map(|value| value.string().unwrap().to_owned())
        .collect()
}

/// A number field of a reply.
fn number(json: &Json, key: &str) -> f64 {
    json.get(key).unwrap().float().unwrap()
}

/// The mass of a part as `inspect-elements` computes it, in kilograms.
fn mass_kg(part: &Json) -> f64 {
    number(part.get("quantities").unwrap().get("mass").unwrap(), "kg")
}
