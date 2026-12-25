// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic scenarios; the fastener values are the shipped synthetic
// library's, which follows no national standard, MPL-2.0.

//! `import-elements` end to end through the real `beamcraft` binary (issue 854, slice 3): one
//! JSON document of plates, holes, bolt groups and welds lands as one revision with a report
//! per entry, a refused entry is named while the rest are authored, a retried operation
//! replays and other bytes under its id are reuse, a document beyond the bound of one revision
//! is refused whole, a document that names one element id twice likewise, and a document whose
//! every entry is refused answers as a rejection that carries the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{self, StoreFixture, at, list, text};

use beamcraft_json::{Json, Limits};
use std::fs;
use std::process::Command;

const SYNTHETIC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/libraries/synthetic-fasteners.usda"
);
const OP: &str = "019a7bf0-0000-7000-8000-00000000c901";
const LOW: &str = "019a7bf0-0000-7000-8000-0000007100f1";
const HIGH: &str = "019a7bf0-0000-7000-8000-0000007100f2";
const GROUP: &str = "019a7bf0-0000-7000-8000-000000710001";
const WELD: &str = "019a7bf0-0000-7000-8000-000000710004";
const CLEAT: &str = "019a7bf0-0000-7000-8000-0000007100b1";
const BAD: &str = "019a7bf0-0000-7000-8000-0000007100b2";

/// A store with two stacked plates and the synthetic bolt published as a definition: the
/// fixture, and the digest a bolt group entry names.
fn prepared(tag: &str) -> (StoreFixture, String) {
    let fixture = StoreFixture::new(tag);
    let store = fixture.root.join("store");
    let root = store.to_str().unwrap().to_owned();
    for (id, z) in [(LOW, "0"), (HIGH, "10")] {
        let (code, body) = StoreFixture::run_in(
            &root,
            "create-plate",
            &[
                "--name",
                "P",
                "--new-id",
                id,
                "--width",
                "1000",
                "--length",
                "500",
                "--thickness",
                "10",
                "--translation",
                &format!("0,0,{z}"),
            ],
        );
        assert_eq!(code, 0, "{body:?}");
    }
    let (code, body) = StoreFixture::run_in(
        &root,
        "define-fastener",
        &[
            "--fastener-library",
            SYNTHETIC,
            "--designation",
            "SYN-BOLT-12x50",
        ],
    );
    assert_eq!(code, 0, "{body:?}");
    let digest = at(&body, &["definition", "digest"])
        .string()
        .unwrap()
        .to_owned();
    (fixture, digest)
}

/// Five entries of one joint: a plate the engine refuses, a cleat of the document, a hole in
/// the cleat, a bolt group of two fasteners through the two plates of the head, and a weld.
fn joint(fastener: &str) -> String {
    [
        format!(r#"{{"kind":"plate","id":"{BAD}","name":"Bad","width_mm":100,"length_mm":100,"thickness_mm":0}}"#),
        format!(r#"{{"kind":"plate","id":"{CLEAT}","name":"Cleat","contour_mm":[[0,0,0],[200,0,0],[200,300,0],[0,300,0]],"thickness_mm":10,"translation_mm":[300,250,20]}}"#),
        format!(r#"{{"kind":"hole","element":"{CLEAT}","hole":{{"round":{{"centre_mm":[100,200],"diameter_mm":22}}}}}}"#),
        format!(
            r#"{{"kind":"bolt_group","id":"{GROUP}","name":"G1","parts":["{LOW}","{HIGH}"],"fastener":"{fastener}","point1_mm":[100,250,0],"point2_mm":[500,250,0],"plane_normal_mm":[0,0,1],"spacing":{{"pitch":{{"count":2,"pitch_mm":150}}}}}}"#
        ),
        format!(r#"{{"kind":"weld","id":"{WELD}","name":"W1","main":"{LOW}","secondary":"{HIGH}","size_mm":6,"location":"site","side":"both"}}"#),
    ]
    .join(",")
}

fn write(fixture: &StoreFixture, name: &str, entries: &str) -> String {
    let path = fixture.root.join(name);
    fs::write(&path, format!(r#"{{"elements":[{entries}]}}"#)).unwrap();
    path.to_str().unwrap().to_owned()
}

/// Runs the CLI with `args` (the import names its own store) and decodes the JSON reply. The
/// config directory is this process's fresh empty one.
fn run(args: &[&str]) -> (i32, Json) {
    let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .args(args)
        .env("BEAMCRAFT_CONFIG_DIR", support::process_config_dir())
        .output()
        .unwrap();
    let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
    (output.status.code().unwrap(), body)
}

fn store_of(fixture: &StoreFixture) -> String {
    fixture.root.join("store").to_str().unwrap().to_owned()
}

/// The identity of the head revision.
fn head(store: &str) -> String {
    let (_, body) = StoreFixture::run_in(store, "open-revision", &[]);
    text(&body, "revision_id")
}

/// The hole records of one plate as `inspect-elements` lists them.
fn holes(store: &str, plate: &str) -> Vec<Json> {
    let (code, body) = StoreFixture::run_in(store, "inspect-elements", &[]);
    assert_eq!(code, 0, "{body:?}");
    let record = list(&body, "plates")
        .iter()
        .find(|entry| text(entry, "element_id") == plate)
        .expect("the plate is in the store");
    at(record, &["hole_records"]).array().unwrap().to_vec()
}

/// A scalar (a string or a number token) as its text.
fn token(json: &Json, key: &str) -> String {
    match json.get(key).unwrap() {
        Json::String(value) => value.clone(),
        Json::Number(value) => value.clone(),
        other => panic!("{key}: unexpected shape {other:?}"),
    }
}

fn count(body: &Json, key: &str) -> String {
    token(at(body, &["counts"]), key)
}

#[test]
fn a_document_lands_as_one_revision_with_a_report_per_entry() {
    let (fixture, fastener) = prepared("import-elements");
    let store = store_of(&fixture);
    let before = head(&store);
    let file = write(&fixture, "joint.json", &joint(&fastener));
    let (code, body) = run(&["import-elements", "--file", &file, "--store", &store]);
    assert_eq!(code, 0, "{body:?}");
    assert_eq!(text(&body, "outcome"), "elements_imported");
    assert_eq!(count(&body, "entries"), "5");
    assert_eq!(count(&body, "authored"), "4");
    assert_eq!(count(&body, "skipped"), "1");
    assert_eq!(count(&body, "plates"), "1");
    assert_eq!(count(&body, "holes"), "1");
    assert_eq!(count(&body, "bolt_groups"), "1");
    assert_eq!(count(&body, "welds"), "1");
    assert_ne!(token(at(&body, &["revision"]), "revision_id"), before);
    // The refused entry is named first, with its reason; the others follow in document order.
    let entries = list(&body, "entries");
    assert_eq!(entries.len(), 5);
    assert_eq!(token(&entries[0], "index"), "0");
    assert_eq!(text(&entries[0], "kind"), "plate");
    assert_eq!(text(&entries[0], "id"), BAD);
    assert!(!entries[0].get("authored").unwrap().boolean().unwrap());
    assert_eq!(text(&entries[0], "code"), "INVALID_ARGUMENT");
    for (position, kind) in ["plate", "hole", "bolt_group", "weld"]
        .into_iter()
        .enumerate()
    {
        let entry = &entries[position + 1];
        assert_eq!(token(entry, "index"), (position + 1).to_string());
        assert_eq!(text(entry, "kind"), kind);
        assert!(
            entry.get("authored").unwrap().boolean().unwrap(),
            "{entry:?}"
        );
        assert!(entry.get("code").is_err(), "{entry:?}");
    }
    // One revision holds the cleat with its hole, the group with the two holes it generated
    // in each plate of the head, and the weld.
    let (_, inspected) = StoreFixture::run_in(&store, "inspect-elements", &[]);
    assert_eq!(list(&inspected, "plates").len(), 3);
    assert_eq!(holes(&store, CLEAT).len(), 1);
    assert_eq!(holes(&store, LOW).len(), 2);
    assert_eq!(holes(&store, HIGH).len(), 2);
    let (_, bolts) = StoreFixture::run_in(&store, "bolts", &[]);
    assert_eq!(list(&bolts, "bolt_groups").len(), 1);
    let (_, welds) = StoreFixture::run_in(&store, "welds", &[]);
    assert_eq!(list(&welds, "welds").len(), 1);
}

#[test]
fn a_retried_import_replays_and_other_bytes_under_the_operation_are_reuse() {
    let (fixture, fastener) = prepared("import-elements-replay");
    let store = store_of(&fixture);
    let file = write(&fixture, "joint.json", &joint(&fastener));
    let args = [
        "import-elements",
        "--file",
        &file,
        "--store",
        &store,
        "--op-id",
        OP,
    ];
    let (code, first) = run(&args);
    assert_eq!(code, 0, "{first:?}");
    let before = head(&store);
    let (code, second) = run(&args);
    assert_eq!(code, 0, "{second:?}");
    assert_eq!(text(&second, "outcome"), "elements_import_replayed");
    assert_eq!(
        at(&second, &["revision", "revision_id"]),
        at(&first, &["revision", "revision_id"])
    );
    assert_eq!(count(&second, "authored"), "4");
    assert_eq!(count(&second, "skipped"), "1");
    assert_eq!(head(&store), before);
    // Other bytes under the same operation id are reuse, and nothing moves.
    let other = write(
        &fixture,
        "other.json",
        &format!(
            r#"{{"kind":"plate","id":"{CLEAT}","width_mm":100,"length_mm":100,"thickness_mm":10}}"#
        ),
    );
    let (code, third) = run(&[
        "import-elements",
        "--file",
        &other,
        "--store",
        &store,
        "--op-id",
        OP,
    ]);
    assert_eq!(code, 2, "{third:?}");
    assert_eq!(text(&third, "code"), "OP_ID_REUSE");
    assert_eq!(head(&store), before);
}

#[test]
fn a_document_beyond_the_bound_of_one_revision_is_refused_whole() {
    let (fixture, _fastener) = prepared("import-elements-bound");
    let store = store_of(&fixture);
    let before = head(&store);
    let entries: Vec<String> = (0..513u32)
        .map(|index| {
            format!(
                r#"{{"kind":"plate","id":"019a7bf0-0000-7000-8000-{:012x}","width_mm":10,"length_mm":10,"thickness_mm":1}}"#,
                0x0000_1000u32 + index
            )
        })
        .collect();
    let file = write(&fixture, "many.json", &entries.join(","));
    let (code, body) = run(&["import-elements", "--file", &file, "--store", &store]);
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "code"), "LIMIT_EXCEEDED");
    assert!(
        text(&body, "message").contains("512"),
        "{}",
        text(&body, "message")
    );
    assert_eq!(head(&store), before);
}

/// A document that names one element id twice is refused whole before any work: the report of
/// a retry could not tell the two entries apart.
#[test]
fn a_document_that_names_one_element_id_twice_is_refused_whole() {
    let (fixture, _fastener) = prepared("import-elements-twice");
    let store = store_of(&fixture);
    let before = head(&store);
    let plate = format!(
        r#"{{"kind":"plate","id":"{CLEAT}","width_mm":100,"length_mm":100,"thickness_mm":10}}"#
    );
    let file = write(&fixture, "twice.json", &format!("{plate},{plate}"));
    let (code, body) = run(&["import-elements", "--file", &file, "--store", &store]);
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "code"), "INVALID_ARGUMENT");
    assert!(
        text(&body, "message").contains("names one element id twice"),
        "{}",
        text(&body, "message")
    );
    assert_eq!(head(&store), before);
}

#[test]
fn a_document_whose_every_entry_is_refused_is_a_rejection_with_the_report() {
    let (fixture, fastener) = prepared("import-elements-refused");
    let store = store_of(&fixture);
    let before = head(&store);
    let entries = [
        // A zero thickness: the engine refuses the plate.
        format!(
            r#"{{"kind":"plate","id":"{BAD}","width_mm":100,"length_mm":100,"thickness_mm":0}}"#
        ),
        // A group over the two plates of the head, at a height no fastener crosses them.
        format!(
            r#"{{"kind":"bolt_group","id":"{GROUP}","name":"G1","parts":["{LOW}","{HIGH}"],"fastener":"{fastener}","point1_mm":[100,250,500],"point2_mm":[500,250,500],"plane_normal_mm":[0,0,1],"spacing":{{"pitch":{{"count":2,"pitch_mm":150}}}}}}"#
        ),
    ];
    let file = write(&fixture, "refused.json", &entries.join(","));
    let (code, body) = run(&["import-elements", "--file", &file, "--store", &store]);
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "outcome"), "rejected");
    assert_eq!(text(&body, "code"), "INVALID_ARGUMENT");
    assert!(
        text(&body, "message").contains("every entry of the document was refused"),
        "{}",
        text(&body, "message")
    );
    let report = list(&body, "diagnostics");
    assert_eq!(report.len(), 2, "{body:?}");
    assert_eq!(token(&report[0], "index"), "0");
    assert_eq!(text(&report[0], "code"), "INVALID_ARGUMENT");
    assert_eq!(token(&report[1], "index"), "1");
    assert_eq!(text(&report[1], "kind"), "bolt_group");
    assert!(!report[1].get("authored").unwrap().boolean().unwrap());
    assert_eq!(head(&store), before);
}

#[test]
fn the_options_are_file_store_and_the_common_identities() {
    let (fixture, _fastener) = prepared("import-elements-options");
    let store = store_of(&fixture);
    let file = write(&fixture, "none.json", "");
    for (args, message) in [
        (
            vec!["import-elements", "--file", &file],
            "--store is required",
        ),
        (
            vec!["import-elements", "--store", &store],
            "--file is required",
        ),
        (
            vec![
                "import-elements",
                "--file",
                &file,
                "--store",
                &store,
                "--no-such-option",
                "x",
            ],
            "unknown or repeated option",
        ),
    ] {
        let (code, body) = run(&args);
        assert_eq!(code, 2, "{args:?}: {body:?}");
        assert!(
            text(&body, "message").contains(message),
            "{args:?}: {}",
            text(&body, "message")
        );
    }
    // The identities are the common five: a malformed one is refused as such.
    let (code, body) = run(&[
        "import-elements",
        "--file",
        &file,
        "--store",
        &store,
        "--op-id",
        "not-a-uuid",
    ]);
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "code"), "INVALID_ID");
    // A document without a readable element is refused as a whole.
    let empty = fixture.root.join("empty.json");
    fs::write(&empty, r#"{"elements":[]}"#).unwrap();
    let (code, body) = run(&[
        "import-elements",
        "--file",
        empty.to_str().unwrap(),
        "--store",
        &store,
    ]);
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "code"), "INVALID_ARGUMENT");
    assert!(
        text(&body, "message").contains("holds no element"),
        "{}",
        text(&body, "message")
    );
}

/// The reply of `import-elements --help` is the help of its family, not a refusal.
#[test]
fn the_command_answers_with_its_help() {
    let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .args(["import-elements", "--help"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        help.contains("import-elements --file FILE --store ROOT"),
        "{help}"
    );
    assert!(help.contains("Bulk import"), "{help}");
}
