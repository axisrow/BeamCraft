// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic IFC text and sources, MPL-2.0.

//! E04/X05 slice 1 end to end through the real CLI binary: `ifc-convert` turns one IFC4
//! delivery into one read-only USD layer plus the loaded/skipped report, refuses everything
//! outside the IFC4 subset, and the converted layer attaches through the reference workflow
//! like any foreign source and reaches the viewport in millimetres after the explicit units
//! correction.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{at, text};

use beamcraft_engine::{ElementKind, Limits as ViewLimits, ViewSnapshot};
use beamcraft_json::Json;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// An IFC4 file with units and a project but no product: nothing to reference.
const UNITS_ONLY: &str = "ISO-10303-21;\n\
HEADER;\n\
FILE_SCHEMA(('IFC4'));\n\
ENDSEC;\n\
DATA;\n\
#1=IFCPROJECT('0YvucVMOX9kw8jhtQ9abcd',*,$,$,$,$,$,$,#2);\n\
#2=IFCUNITASSIGNMENT((#4));\n\
#4=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);\n\
ENDSEC;\n\
END-ISO-10303-21;\n";

/// The committed fixture path.
fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ifc/plate-hole.ifc")
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "e04-ifc-convert-{}-{}",
            crate::support::boot_nonce(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("store")).unwrap();
        Self { root }
    }
    fn store(&self) -> String {
        self.root.join("store").to_str().unwrap().to_owned()
    }
    fn path(&self, name: &str) -> String {
        self.root.join(name).to_str().unwrap().to_owned()
    }
    fn run(&self, args: &[&str]) -> (i32, Json) {
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args(args)
            .output()
            .unwrap();
        let body =
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
        (output.status.code().unwrap(), body)
    }
    fn ok(&self, args: &[&str]) -> Json {
        let (code, body) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {body:?}");
        body
    }
    fn refused(&self, args: &[&str]) -> String {
        let (code, body) = self.run(args);
        assert_eq!(code, 2, "{args:?}: {body:?}");
        text(&body, "code")
    }
    fn view(&self) -> ViewSnapshot {
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args(["export-view", "--store", &self.store(), "--out", "-"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        ViewSnapshot::from_bundle(&output.stdout, &ViewLimits::default()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The text of a JSON number at a `path`.
fn number<'a>(json: &'a Json, path: &[&str]) -> &'a str {
    match at(json, path) {
        Json::Number(text) => text,
        other => panic!("a number at {path:?}: {other:?}"),
    }
}

/// The value of a JSON bool at a `path`.
fn boolean(json: &Json, path: &[&str]) -> bool {
    match at(json, path) {
        Json::Bool(value) => *value,
        other => panic!("a bool at {path:?}: {other:?}"),
    }
}

/// Whether the `skipped.classes` pairs list the named input class.
fn lists_skipped(json: &Json, name: &str) -> bool {
    at(json, &["skipped", "classes"])
        .array()
        .unwrap()
        .iter()
        .any(|pair| match pair.array().unwrap().first() {
            Some(Json::String(value)) => value == name,
            _ => false,
        })
}

#[test]
fn the_fixture_converts_with_loaded_and_skipped_facts() {
    let fixture = Fixture::new();
    let source = fixture_path().to_str().unwrap().to_owned();
    let out = fixture.path("plate-hole.usda");
    let args = ["ifc-convert", "--source", &source, "--output", &out];
    let (code, body) = fixture.run(&args);
    assert_eq!(code, 0, "{body:?}");
    assert_eq!(text(&body, "outcome"), "ifc_converted");
    let expected = beamcraft_model::digest::Sha256::digest(&fs::read(&source).unwrap())
        .ok()
        .unwrap()
        .to_string();
    let source_facts = at(&body, &["source"]);
    assert_eq!(text(source_facts, "sha256"), expected);
    assert_eq!(text(source_facts, "schema"), "IFC4");
    assert_eq!(
        number(source_facts, &["bytes"]),
        fs::metadata(&source).unwrap().len().to_string()
    );
    // The loaded side: both plates, their identities and meshes.
    let loaded = at(&body, &["layer"]);
    assert_eq!(number(loaded, &["meshes"]), "2");
    assert_eq!(number(loaded, &["global_ids"]), "4");
    assert_eq!(number(loaded, &["classes", "IfcPlate"]), "2", "{loaded:?}");
    assert!(number(loaded, &["prims"]).parse::<u64>().unwrap() >= 4);
    // The skipped side: helper entities never yield a classed prim; the plates do not.
    assert!(lists_skipped(&body, "IFCUNITASSIGNMENT"), "{body:?}");
    assert!(lists_skipped(&body, "IFCLOCALPLACEMENT"));
    assert!(!lists_skipped(&body, "IFCPLATE"));
    assert!(!boolean(&body, &["skipped", "truncated"]));
    // The layer declares the workflow's frame: metres, Z up, a default prim.
    let units = at(&body, &["declared_units"]);
    assert_eq!(number(units, &["meters_per_unit"]), "1");
    assert_eq!(text(units, "up_axis"), "Z");
    let layer_text = fs::read_to_string(&out).unwrap();
    assert!(layer_text.starts_with("#usda 1.0"));
    assert!(layer_text.contains(r#"upAxis = "Z""#));
    assert!(layer_text.contains(r#"defaultPrim = "World""#));
    // The same bytes answer with the same report and the same layer.
    let out2 = fixture.path("plate-hole-again.usda");
    let (_, second) = fixture.run(&["ifc-convert", "--source", &source, "--output", &out2]);
    assert_eq!(body, second);
    assert_eq!(fs::read(&out).unwrap(), fs::read(&out2).unwrap());
}

#[test]
fn the_converted_layer_attaches_and_reads_in_millimetres() {
    let fixture = Fixture::new();
    let source = fixture_path().to_str().unwrap().to_owned();
    let out = fixture.path("plate-hole.usda");
    fixture.ok(&["ifc-convert", "--source", &source, "--output", &out]);
    let id = "019a7bf0-0000-7000-8000-000000000527";
    fixture.ok(&[
        "attach-reference",
        "--store",
        &fixture.store(),
        "--source",
        &out,
        "--new-id",
        id,
    ]);
    let snapshot = fixture.view();
    assert_eq!(
        snapshot.len(),
        1,
        "the converted reference reaches the viewport"
    );
    assert_eq!(snapshot.elements()[0].kind, ElementKind::Reference);
    // Uncorrected, the metre layer reads as millimetres: a hundredth of its size.
    let bounds = &snapshot.elements()[0].full.world_bounds;
    assert!(bounds.max[0] < 1.0, "{bounds:?}");
    // The explicit correction reads the layer as metres and keeps IFC's own Z-up frame.
    fixture.ok(&[
        "correct-reference-units",
        "--store",
        &fixture.store(),
        "--id",
        id,
        "--meters-per-unit",
        "1",
        "--up-axis",
        "Z",
    ]);
    let corrected = fixture.view();
    let bounds = &corrected.elements()[0].full.world_bounds;
    let close = |value: f64, expected: f64| (value - expected).abs() < 0.01;
    assert!(
        close(bounds.min[0], 0.0) && close(bounds.min[1], 0.0) && close(bounds.min[2], 0.0),
        "{bounds:?}"
    );
    // 260 x 80 x 10 mm: the two plates of the fixture, back at model scale.
    assert!(close(bounds.max[0], 260.0), "{bounds:?}");
    assert!(close(bounds.max[1], 80.0), "{bounds:?}");
    assert!(close(bounds.max[2], 10.0), "{bounds:?}");
}

#[test]
fn anything_outside_the_ifc4_subset_is_refused() {
    let fixture = Fixture::new();
    let out = fixture.path("old.usda");
    // IFC2X3: a loss for ifc-inspect, a refusal for the conversion.
    let old = fixture.path("old.ifc");
    fs::write(&old, "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('IFC2X3'));\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n").unwrap();
    assert_eq!(
        fixture.refused(&["ifc-convert", "--source", &old, "--output", &out]),
        "INVALID_ARGUMENT"
    );
    // Not a STEP file at all.
    let garbage = fixture.path("garbage.ifc");
    fs::write(&garbage, "hello world, not a step file\n").unwrap();
    assert_eq!(
        fixture.refused(&["ifc-convert", "--source", &garbage, "--output", &out]),
        "INVALID_ARGUMENT"
    );
    // Readable IFC4 but no renderable geometry.
    let empty = fixture.path("units.ifc");
    fs::write(&empty, UNITS_ONLY).unwrap();
    let (code, body) = fixture.run(&["ifc-convert", "--source", &empty, "--output", &out]);
    assert_eq!(code, 2);
    assert_eq!(text(&body, "code"), "INVALID_ARGUMENT");
    assert_eq!(
        text(&body, "message"),
        "the file holds no renderable geometry for a reference"
    );
    // A network path is refused on its text alone, before any I/O.
    assert_eq!(
        fixture.refused(&[
            "ifc-convert",
            "--source",
            "https://example.com/model.ifc",
            "--output",
            &out
        ]),
        "PERMISSION_DENIED"
    );
    assert_eq!(
        fixture.refused(&[
            "ifc-convert",
            "--source",
            fixture_path().to_str().unwrap(),
            "--output",
            "https://example.com/out.usda"
        ]),
        "PERMISSION_DENIED"
    );
}

#[test]
fn an_existing_output_is_kept_until_overwrite_is_asked() {
    let fixture = Fixture::new();
    let source = fixture_path().to_str().unwrap().to_owned();
    let out = fixture.path("plate-hole.usda");
    fixture.ok(&["ifc-convert", "--source", &source, "--output", &out]);
    let before = fs::read(&out).unwrap();
    assert_eq!(
        fixture.refused(&["ifc-convert", "--source", &source, "--output", &out]),
        "INVALID_ARGUMENT"
    );
    assert_eq!(fs::read(&out).unwrap(), before);
    fixture.ok(&[
        "ifc-convert",
        "--source",
        &source,
        "--output",
        &out,
        "--overwrite",
    ]);
    assert_eq!(fs::read(&out).unwrap(), before, "deterministic conversion");
}
