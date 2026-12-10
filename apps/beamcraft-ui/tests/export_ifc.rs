// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! IFC export from a worker-only installation, compared with the public CLI contract.

#![allow(clippy::unwrap_used)]

use crate::support;
use beamcraft_commands::worker::{IfcExport, export_ifc_at};
use beamcraft_host::control::{Cancellation, Control};
use beamcraft_json::{Json, Limits};
use std::path::Path;
use std::process::Command;

#[test]
fn standalone_ifc_export_matches_cli_bytes_and_overwrite_refusal() {
    let ui = Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"));
    let cli = support::cli(ui).unwrap();
    let staged = support::worker_for(ui);
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("native-ifc-export-{}", support::boot_nonce()));
    let store = root.join("store");
    std::fs::create_dir_all(&store).unwrap();
    let worker = root.join(staged.file_name().unwrap());
    std::fs::copy(staged, &worker).unwrap();
    assert!(!root.join(cli.file_name().unwrap()).exists());

    let run = |args: &[&str]| {
        let output = Command::new(&cli)
            .args(args)
            .args(["--store", store.to_str().unwrap()])
            .output()
            .unwrap();
        let reply = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
        (output.status.success(), reply)
    };
    let (created, reply) = run(&[
        "create-plate",
        "--width",
        "600",
        "--length",
        "350",
        "--thickness",
        "18",
    ]);
    assert!(created, "{reply:?}");

    let hand = root.join("cli.ifc");
    let cli_args = ["export-ifc", "--out", hand.to_str().unwrap()];
    let (exported, reply) = run(&cli_args);
    assert!(exported, "{reply:?}");
    let native = root.join("worker.ifc");
    let control = Control::new(None, Cancellation::default()).unwrap();
    let request = |overwrite| IfcExport {
        store: store.clone(),
        output: native.clone(),
        overwrite,
    };
    let report = export_ifc_at(&worker, request(false), &control).unwrap();
    let bytes = std::fs::read(&native).unwrap();
    assert_eq!(bytes, std::fs::read(&hand).unwrap());
    assert_eq!(report.exported, 1);
    assert_eq!(report.bytes, u64::try_from(bytes.len()).unwrap());
    assert_eq!(
        report.sha256,
        reply
            .get("output")
            .and_then(|output| output.get("sha256"))
            .and_then(Json::string)
            .unwrap()
    );

    let stopped = export_ifc_at(&worker, request(false), &control).unwrap_err();
    let (exported, refused) = run(&cli_args);
    assert!(!exported);
    assert_eq!(
        stopped.code.as_str(),
        refused.get("code").and_then(Json::string).unwrap()
    );
    assert_eq!(std::fs::read(&native).unwrap(), bytes);
    export_ifc_at(&worker, request(true), &control).unwrap();
    assert_eq!(std::fs::read(native).unwrap(), bytes);
    std::fs::remove_dir_all(root).unwrap();
}
