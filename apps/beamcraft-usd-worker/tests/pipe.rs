// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Exercises the packaged worker directly, independent of the CLI.

#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn a_versioned_ifc_request_returns_a_typed_refusal() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_beamcraft-usd-worker"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(
        br#"BCWORK26{"ForeignView":{"source":"https://example.invalid/model.ifc","include_bodies":false}}"#,
    ).unwrap();
    let reply = child.wait_with_output().unwrap();
    assert!(reply.status.success());
    let payload = reply.stdout.strip_prefix(b"BCWORK26").unwrap();
    let (length, payload) = payload.split_at_checked(4).unwrap();
    let length = u32::from_le_bytes(length.try_into().unwrap()) as usize;
    assert_eq!(payload.len(), length);
    let payload = std::str::from_utf8(payload).unwrap();
    assert!(payload.contains("\"Refusal\""), "{payload}");
    assert!(payload.contains("PERMISSION_DENIED"), "{payload}");
}

#[test]
fn an_unknown_protocol_version_is_refused_without_a_reply() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_beamcraft-usd-worker"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"BCWORK00").unwrap();
    let reply = child.wait_with_output().unwrap();
    assert!(!reply.status.success());
    assert!(reply.stdout.is_empty());
}
