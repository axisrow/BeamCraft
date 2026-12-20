// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `id-new` end to end (`#854`): a real `beamcraft id-new` process mints canonical
//! lowercase UUIDv7 identities with no store opened, the count option bounds the reply,
//! and a minted identity is accepted by a command input that demands the canonical form.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{StoreFixture, at, list, text};
use beamcraft_json::{Json, Limits};
use std::process::Command;

fn id_new(extra: &[&str]) -> (i32, Json) {
    let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .arg("id-new")
        .args(extra)
        .env("BEAMCRAFT_CONFIG_DIR", crate::support::process_config_dir())
        .output()
        .unwrap();
    let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
    (output.status.code().unwrap(), body)
}

#[test]
fn id_new_mints_canonical_identities_without_a_store() {
    let (code, one) = id_new(&[]);
    assert_eq!(code, 0);
    assert_eq!(text(&one, "outcome"), "ids_minted");
    assert_eq!(at(&one, &["count"]).unsigned().unwrap(), 1);
    // Canonical: full form, lowercase, version 7, variant bits set.
    let minted = list(&one, "ids")[0].string().unwrap().to_owned();
    assert_eq!(minted.len(), 36);
    assert_eq!(minted, minted.to_lowercase());
    assert_eq!(minted.as_bytes()[14], b'7');
    assert!(matches!(minted.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
    let (code, many) = id_new(&["--count", "1000"]);
    assert_eq!(code, 0);
    assert_eq!(at(&many, &["count"]).unsigned().unwrap(), 1000);
    assert_eq!(list(&many, "ids").len(), 1000);
}

#[test]
fn id_new_refuses_out_of_bounds_counts_and_unknown_options() {
    for extra in [
        &["--count", "0"][..],
        &["--count", "1001"],
        &["--count", "x"],
        &["--store", "/tmp/s"],
    ] {
        let (code, body) = id_new(extra);
        assert_eq!(code, 2, "{extra:?}");
        assert_eq!(text(&body, "outcome"), "rejected");
        assert_eq!(text(&body, "code"), "INVALID_ARGUMENT");
    }
}

#[test]
fn a_minted_identity_is_accepted_by_a_command_input() {
    let f = StoreFixture::new("ids");
    let (code, minted) = id_new(&["--count", "2"]);
    assert_eq!(code, 0);
    let ids = list(&minted, "ids");
    let new_id = ids[0].string().unwrap();
    let op_id = ids[1].string().unwrap();
    // `create-plate --new-id` refuses anything that is not a full canonical UUIDv7, so
    // the acceptance of the minted pair is the canonical-form proof.
    let (code, created) = f.run(
        "create-plate",
        &[
            "--new-id",
            new_id,
            "--op-id",
            op_id,
            "--width",
            "200",
            "--length",
            "200",
            "--thickness",
            "8",
        ],
    );
    assert_eq!(code, 0, "{created:?}");
    assert_eq!(text(&created, "outcome"), "plate_created");
    assert_eq!(text(&created, "op_id"), op_id);
}
