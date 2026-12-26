// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! #858: `calc` through the real binary — the reply and its basis, the refusals, and every
//! geometry rule against what the engine builds: the world bounds of the members it creates
//! and the contact verdicts of `check-model` on the numbers of the issue. The recorded derived
//! size and point ride the same binary: `record-create` re-derives them before it stores them,
//! and `check-model` judges the model against them. `check-calculations` audits those records:
//! it recomputes each stored value and judges it on the body, and runs nothing else.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{self, Scripted, at, list, text};
use beamcraft_host::{
    ids::IdSource,
    revision::{ExpectedBase, LayerEntry, NoFault, RevisionDraft, RevisionStore, Uuid7},
    storage::BlobStore,
};
use beamcraft_json::{Json, Limits};
use std::process::Command;

const ACTOR: &str = "0199e7a0-0000-7000-8000-0000000000c8";

/// The words of one command line, for the argument arrays.
fn words(line: &str) -> Vec<&str> {
    line.split_whitespace().collect()
}

fn spawn(line: &str) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .arg("calc")
        .args(words(line))
        .env("BEAMCRAFT_CONFIG_DIR", support::process_config_dir())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

fn calc(line: &str) -> (i32, Json) {
    let (code, out) = spawn(line);
    (
        code,
        beamcraft_json::decode(out.as_bytes(), &Limits::DEFAULT).unwrap(),
    )
}

fn ok(line: &str) -> Json {
    let (code, reply) = calc(line);
    assert_eq!(code, 0, "{line}: {reply:?}");
    reply
}

fn named<'a>(reply: &'a Json, key: &str, name: &str) -> &'a Json {
    list(reply, key)
        .iter()
        .find(|entry| text(entry, "name") == name)
        .unwrap_or_else(|| panic!("no {key} named {name} in {reply:?}"))
}

fn scalar(reply: &Json, name: &str) -> f64 {
    at(named(reply, "results", name), &["value"])
        .float()
        .unwrap()
}

fn point(reply: &Json, name: &str) -> [f64; 3] {
    floats(at(named(reply, "results", name), &["value"]))
        .try_into()
        .unwrap()
}

fn close(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-3, "{got} vs {want}");
}

fn place([x, y, z]: [f64; 3]) -> String {
    format!("{x},{y},{z}")
}

/// A point as the message of a finding shows it: to a micrometre, without trailing zeros.
fn shown([x, y, z]: [f64; 3]) -> String {
    [x, y, z]
        .map(|c| format!("{c:.6}"))
        .map(|c| match c.split_once('.') {
            Some((whole, fraction)) if fraction.trim_end_matches('0').is_empty() => {
                whole.to_owned()
            }
            Some((whole, fraction)) => format!("{whole}.{}", fraction.trim_end_matches('0')),
            None => c,
        })
        .join(",")
}

fn floats(json: &Json) -> Vec<f64> {
    json.array()
        .unwrap()
        .iter()
        .map(|v| v.float().unwrap())
        .collect()
}

struct Fixture {
    shared: support::StoreFixture,
    /// How many projects this fixture created: each gets its own name.
    projects: std::cell::Cell<usize>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            shared: support::StoreFixture::new("calc"),
            projects: std::cell::Cell::new(0),
        }
    }
    fn path(&self, name: &str) -> String {
        let path = self.shared.root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path.to_str().unwrap().to_owned()
    }
    /// A project with the shipped russia environment: its catalogue answers `calc --profile`.
    #[rustfmt::skip]
    fn project(&self) -> String {
        let name = format!("CalcModel{}", self.projects.replace(self.projects.get() + 1));
        let (parent, config) = (self.path("models"), self.path("config"));
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args(words(&format!(
                "create-project --parent {parent} --name {name} --actor-id {ACTOR} \
                 --config-dir {config} --environment russia"
            )))
            .env_remove("BEAMCRAFT_CONFIG_DIR")
            .output()
            .unwrap();
        let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
        assert_eq!(output.status.code(), Some(0), "{body:?}");
        text(at(&body, &["project"]), "path")
    }
    fn script(&self, store: &str, lines: &[Scripted]) -> Vec<Json> {
        support::script_lines(&self.shared.root, store, lines)
    }
    /// The `check-model` verdict of the head: red exits 2, which is a completed check.
    fn check(&self, store: &str) -> Json {
        let (_, reply) = support::StoreFixture::run_in(store, "check-model", &[]);
        assert!(reply.get("status").is_ok(), "{reply:?}");
        reply
    }
}

#[rustfmt::skip]
#[test]
fn calc_answers_with_its_rule_basis_inputs_and_results() {
    let slope = ok("--rule points --input p1=0,0,15025 --input p2=12000,0,17825");
    assert_eq!(text(&slope, "outcome"), "calculated");
    assert_eq!(text(&slope, "rule"), "points");
    assert_eq!(text(at(&slope, &["basis"]), "kind"), "geometry");
    assert_eq!(list(&slope, "inputs").len(), 2);
    close(scalar(&slope, "slope"), 0.233333);
    close(scalar(&slope, "angle_deg"), 13.134022);
    let cosine = named(&slope, "results", "cos");
    assert_eq!(text(cosine, "unit"), "ratio");
    assert_eq!(text(cosine, "formula"), "cos(a)");

    let gap = ok("--rule sp16-2017-truss-gap --input t=10");
    let basis = at(&gap, &["basis"]);
    assert_eq!(text(basis, "kind"), "standard");
    assert_eq!(text(basis, "document"), "SP 16.13330");
    assert!(text(basis, "edition").contains("2017"));
    assert_eq!(text(basis, "clause"), "15.2.3");
    assert!(!text(basis, "retrieved").is_empty());
    close(scalar(&gap, "gap_mm"), 40.0);
}

#[rustfmt::skip]
#[test]
fn an_unpinned_rule_is_refused_and_the_pinned_ones_are_listed() {
    let (code, reply) = calc("--rule sp16-2017-stiffener-thickness");
    assert_eq!(code, 2);
    assert_eq!(text(&reply, "code"), "NOT_FOUND");
    let message = text(&reply, "message");
    assert!(message.contains("sp16-2017-bolt-spacing") && message.contains("sp16-2017-truss-gap"));
    let listed = ok("");
    assert_eq!(text(&listed, "outcome"), "rules_listed");
    assert_eq!(list(&listed, "rules").len(), 10);
    for rule in list(&listed, "rules") {
        assert!(!text(rule, "title").is_empty() && !list(rule, "inputs").is_empty());
    }
    let (code, reply) = calc("--rule points --input p1=0,0,0 --input h=5");
    assert_eq!(code, 2);
    assert!(text(&reply, "message").contains("takes no input named h"));
    let book = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .args(["calc", "--help"])
        .env("BEAMCRAFT_CONFIG_DIR", support::process_config_dir())
        .output()
        .unwrap();
    assert_eq!(book.status.code(), Some(0));
    let book = String::from_utf8(book.stdout).unwrap();
    assert!(book.contains("member-station") && !book.trim_start().starts_with('{'));
}

#[rustfmt::skip]
#[test]
fn a_missing_input_or_a_design_calculation_is_named() {
    let line = "--rule member-station --input p1=0,0,0 --input p2=1,0,0 --input station=0,0,0";
    let (code, reply) = calc(line);
    assert_eq!(code, 2);
    assert_eq!(text(&reply, "code"), "INVALID_ARGUMENT");
    let diagnostic = &list(&reply, "diagnostics")[0];
    assert_eq!(text(diagnostic, "rule"), "member-station");
    assert_eq!(list(diagnostic, "missing_inputs")[0].string().unwrap(), "h");
    assert!(text(&reply, "message").contains("input h is required"));

    let line = "--rule sp16-2017-fillet-weld --input t=10 --input T=50 --input joint=double";
    let (code, reply) = calc(line);
    assert_eq!(code, 2);
    assert_eq!(text(&reply, "code"), "DEPENDENCY_UNAVAILABLE");
    assert!(text(&reply, "message").contains("design calculation"));
    let missing = list(&list(&reply, "diagnostics")[0], "missing_inputs")[0]
        .string()
        .unwrap();
    assert!(missing.contains("design calculation"), "{missing}");

    for (line, message) in [
        ("--no-such-option x", "unknown or repeated option"),
        ("--rule points --input p1", "--input takes NAME=VALUE"),
    ] {
        let (code, reply) = calc(line);
        assert_eq!((code, text(&reply, "message").as_str()), (2, message));
    }
}

#[rustfmt::skip]
#[test]
fn catalogue_sizes_match_what_the_engine_builds() {
    let f = Fixture::new();
    let store = f.project();
    // The vertical 180x140 tube of the issue: 140 lies along X, 180 along Y.
    let frame = "--rule section-frame --profile 180x140x6 --input p1=0,0,0 --input p2=0,0,3000";
    let tube = ok(&format!("--store {store} {frame}"));
    assert_eq!(at(named(&tube, "inputs", "h"), &["value"]).float().unwrap(), 180.0);
    assert_eq!(at(named(&tube, "inputs", "b"), &["value"]).float().unwrap(), 140.0);
    let source = text(named(&tube, "inputs", "b"), "source");
    assert!(source.contains("GOST 30245-2003 180x140x6"), "{source}");
    assert!(source.contains("russia-gost-30245-profiles"), "{source}");
    close(scalar(&tube, "x_extent_mm"), 140.0);
    close(scalar(&tube, "y_extent_mm"), 180.0);

    // The member rules take a section as its centred rectangle: an angle is refused and told
    // why, while section-frame, which needs only the box, takes it.
    let axis = "--input p1=0,0,0 --input p2=3000,0,0";
    let line = format!("--store {store} --rule member-station --profile L-75x75x6 {axis} --input station=0,0,0");
    let (code, reply) = calc(&line);
    assert_eq!(code, 2);
    assert_eq!(text(&reply, "code"), "UNSUPPORTED_GEOMETRY");
    assert!(text(&reply, "message").contains("centred b by h rectangle"), "{reply:?}");
    let angle = ok(&format!("--store {store} --rule section-frame --profile L-75x75x6 {axis}"));
    close(scalar(&angle, "z_extent_mm"), 75.0);

    let defs = f.script(&store, &[Scripted::ok(&words(&format!("define-material --store {store} --density 7850")))]);
    let material = text(at(&defs[0], &["definition"]), "digest");
    let mut expected = Vec::new();
    let mut lines = Vec::new();
    for (profile, start, end) in [
        ("180x140x6", "0,0,0", "0,0,3000"),
        ("180x140x6", "0,0,0", "12000,0,2800"),
        ("35B1", "12000,0,15025", "0,0,17825"),
        ("35B1", "0,0,0", "6000,0,0"),
    ] {
        let line = format!("--store {store} --rule section-frame --profile {profile} --input p1={start} --input p2={end}");
        let calc_box = ok(&line);
        let low = point(&calc_box, "world_min");
        let high = point(&calc_box, "world_max");
        close(high[0] - low[0], scalar(&calc_box, "x_extent_mm"));
        expected.push([low, high]);
        let line = format!("create-member --store {store} --profile {profile} --material-digest {material} --start {start} --end {end}");
        lines.push(Scripted::ok(&words(&line)));
    }
    lines.push(Scripted::ok(&words(&format!("inspect-elements --store {store}"))));
    let inspected = f.script(&store, &lines).pop().unwrap();
    let elements = at(&inspected, &["snapshot"]).get("elements").unwrap().array().unwrap();
    assert_eq!(elements.len(), 4);
    for [low, high] in expected {
        let found = elements.iter().any(|element| {
            floats(element.get("world_min_mm").unwrap()).into_iter().zip(low)
                .chain(floats(element.get("world_max_mm").unwrap()).into_iter().zip(high))
                .all(|(got, want)| (got - want).abs() < 1e-3)
        });
        assert!(found, "no member has the box {low:?} to {high:?}");
    }
}

/// A roof: both chords of 35B1 from the eaves to the given axis ends, and a 60x200 purlin
/// resting on the right chord between x = 12000 and x = 1000. Returns the `check-model`
/// verdict of the result.
#[rustfmt::skip]
fn roof(f: &Fixture, right: [f64; 3], left: [f64; 3], purlin: [[f64; 3]; 2]) -> Json {
    let store = f.project();
    let defs = f.script(&store, &[
        Scripted::ok(&words(&format!("define-material --store {store} --density 7850"))),
        Scripted::ok(&words(&format!("define-profile --store {store} --width 60 --height 200"))),
    ]);
    let (material, section) = (
        text(at(&defs[0], &["definition"]), "digest"),
        text(at(&defs[1], &["definition"]), "digest"),
    );
    let chord = |start: [f64; 3], end: [f64; 3]| {
        let line = format!("create-member --store {store} --profile 35B1 --material-digest {material} --start {} --end {}", place(start), place(end));
        Scripted::ok(&words(&line))
    };
    let line = format!("create-member --store {store} --profile-digest {section} --material-digest {material} --start {} --end {}", place(purlin[0]), place(purlin[1]));
    f.script(&store, &[chord([12000.0, 0.0, 15025.0], right), chord([-12000.0, 0.0, 15025.0], left), Scripted::ok(&words(&line))]);
    f.check(&store)
}

fn clashes(verdict: &Json) -> u64 {
    at(
        verdict.get("counts").unwrap().get("PART_CLASH").unwrap(),
        &["fail"],
    )
    .unsigned()
    .unwrap()
}

#[rustfmt::skip]
#[test]
fn the_hand_made_numbers_of_the_issue_clash_and_the_derived_ones_do_not() {
    let f = Fixture::new();
    let store = f.project();
    let c = |line: &str| ok(&format!("--store {store} --rule {line}"));
    let cosine = scalar(&c("points --input p1=0,0,15025 --input p2=12000,0,17825"), "cos");
    let axis = "--input p1=12000,0,15025 --input p2=0,0,17825";

    // Mistake 1: the top above an axis point is h / (2 cos a) from it, not (h/2) cos a.
    let top = |x: i32| point(&c(&format!("member-station {axis} --input h=346 --input station={x},0,0")), "top");
    let offset = |h: i32| scalar(&c(&format!("member-station {axis} --input h={h} --input station=12000,0,0")), "offset_mm");
    close(offset(346), 177.647);
    close(173.0 * cosine, 168.4745);
    let (a, b) = (top(12000), top(1000));
    let lift = offset(200);
    let derived = [[a[0], a[1], a[2] + lift], [b[0], b[1], b[2] + lift]];
    let handmade = [
        [a[0], a[1], 15025.0 + 273.0 * cosine],
        [b[0], b[1], b[2] - offset(346) + 273.0 * cosine],
    ];

    // Mistake 4: each chord ends where a square cut puts its lower corner under the axis point.
    let end = |side: i32| {
        let line = format!("end-cut --input p1={},0,15025 --input p2=0,0,17825 --input h=346 --input cut=square --input corner=underside", 12000 * side);
        point(&c(&line), "axis_end")
    };
    let (right, left) = (end(1), end(-1));
    close(right[0], 39.3107);
    close(left[0], -39.3107);
    let ridge = [0.0, 0.0, 17825.0];
    let good = roof(&f, right, left, derived);
    assert_eq!(text(&good, "status"), "green", "{good:?}");
    assert_eq!(clashes(&good), 0);
    let bad = roof(&f, ridge, ridge, handmade);
    assert_eq!(text(&bad, "status"), "red");
    assert!(clashes(&bad) >= 2, "{bad:?}");

    // Mistake 2: the end of a diagonal lies on the underside of the chord, not on its top.
    let meets = |side: &str| {
        let line = format!("member-intersection --input a1=0,0,15025 --input b1=12000,0,17825 --input h=346 --input a2=6000,0,12000 --input b2=6000,0,17000 --input side={side}");
        point(&c(&line), "point")[2]
    };
    close(meets("top") - meets("underside"), 355.294);
}

// The recorded derived size (issue 858, contract 15.5): the synthetic model is the vertical
// 180x140x6 tube of the issue, whose 140 mm lie along X.

/// The ids of the tube and of its derived requirement, pinned so the lines of one script can
/// name them.
const TUBE: &str = "0199e7a0-0000-7000-8000-0000000000d1";
const DERIVED: &str = "0199e7a0-0000-7000-8000-0000000000d2";

/// The derivation of the tube's 140 mm along X, as `record-create` takes it after `calc`.
const FRAME: &str = "--rule section-frame --input p1=0,0,0 --input p2=0,0,3000 --input h=180 --input b=140 --result x_extent_mm";

const READ_FROM: &str = "catalogue_GOST_30245-2003_180x140x6";

fn tube_line(store: &str, material: &str, extra: &str) -> Scripted {
    Scripted::ok(&words(&format!(
        "create-member --store {store} --name tube --new-id {TUBE} --profile 180x140x6 \
         --material-digest {material} --start 0,0,0 --end 0,0,3000 {extra}"
    )))
}

/// The `record-create` line of the tube's size along X: the rule and the inputs `calc` took,
/// the result it named and the value it gave.
fn derived_line(store: &str, target: &str, required: &str) -> Scripted {
    Scripted::ok(&words(&format!(
        "record-create --store {store} --name tube_along_x --kind derived_requirement \
         --target {target} --axis x {FRAME} --required-mm {required} --tolerance-mm 1 \
         --read-from {READ_FROM} --new-id {DERIVED}"
    )))
}

fn derived_record(reply: &Json) -> &Json {
    list(reply, "records")
        .iter()
        .find(|record| text(record, "kind") == "derived_requirement")
        .unwrap_or_else(|| panic!("no derived requirement in {reply:?}"))
}

fn rule_count(reply: &Json, rule: &str, status: &str) -> u64 {
    at(at(reply, &["counts"]).get(rule).unwrap(), &[status])
        .unsigned()
        .unwrap()
}

fn material(f: &Fixture, store: &str) -> String {
    let defs = f.script(
        store,
        &[Scripted::ok(&words(&format!(
            "define-material --store {store} --density 7850"
        )))],
    );
    text(at(&defs[0], &["definition"]), "digest")
}

#[rustfmt::skip]
#[test]
fn a_recorded_derived_size_the_body_meets_leaves_check_model_green() {
    let f = Fixture::new();
    let store = f.project();
    let steel = material(&f, &store);
    // The agent computes first: the catalogue answers h and b, and the rule gives 140 along X.
    let frame = ok(&format!("--store {store} --rule section-frame --profile 180x140x6 --input p1=0,0,0 --input p2=0,0,3000"));
    let given = scalar(&frame, "x_extent_mm");
    close(given, 140.0);
    let replies = f.script(&store, &[
        tube_line(&store, &steel, ""),
        derived_line(&store, TUBE, &format!("{given}")),
        Scripted::ok(&words(&format!("record-list --store {store}"))),
        Scripted::ok(&words(&format!("check-model --store {store}"))),
    ]);
    let (created, listed, checked) = (&replies[1], &replies[2], &replies[3]);
    assert_eq!(text(created, "outcome"), "record_created");
    let record = derived_record(created);
    assert_eq!(text(record, "id"), DERIVED);
    assert_eq!(text(record, "target"), TUBE);
    assert_eq!(text(record, "axis"), "x");
    assert_eq!(text(record, "rule"), "section-frame");
    assert_eq!(text(record, "result"), "x_extent_mm");
    let inputs: Vec<&str> = list(record, "inputs").iter().map(|i| i.string().unwrap()).collect();
    assert_eq!(inputs, ["p1=0,0,0", "p2=0,0,3000", "h=180", "b=140"]);
    assert_eq!(at(record, &["required_mm"]).float().unwrap(), 140.0);
    assert_eq!(at(record, &["tolerance_mm"]).float().unwrap(), 1.0);
    assert_eq!(text(record, "read_from"), READ_FROM);
    // The recording write's own summary is green: the body meets the size.
    let summary = at(created, &["checks"]);
    assert_eq!(text(summary, "status"), "green", "{summary:?}");
    assert_eq!(rule_count(summary, "DERIVED_MISMATCH", "fail"), 0);
    // The stored derivation reads back unchanged, and the check of the head is green with
    // the rule applicable.
    assert_eq!(derived_record(listed), record);
    assert_eq!(text(checked, "status"), "green", "{checked:?}");
    assert_eq!(rule_count(checked, "DERIVED_MISMATCH", "fail"), 0);
    assert_eq!(rule_count(checked, "DERIVED_MISMATCH", "unknown"), 0);
    assert!(text(at(checked, &["coverage"]), "limitations")
        .contains("the derived rule ran over 1 recorded requirement"));
}

#[rustfmt::skip]
#[test]
fn a_body_that_misses_the_recorded_size_is_red_with_the_rule_and_both_values() {
    let f = Fixture::new();
    let store = f.project();
    let steel = material(&f, &store);
    // Mistake 3 of the issue: the tube is placed with its 180 mm along X. The calculator
    // says the same of that body, so the mismatch is the placement, not the derivation.
    let rolled = ok(&format!("--store {store} --rule section-frame --profile 180x140x6 --input p1=0,0,0 --input p2=0,0,3000 --input roll=1.5707963267948966"));
    close(scalar(&rolled, "x_extent_mm"), 180.0);
    let replies = f.script(&store, &[
        tube_line(&store, &steel, "--roll 1.5707963267948966"),
        derived_line(&store, TUBE, "140"),
        Scripted::refused(&words(&format!("check-model --store {store}"))),
    ]);
    let (created, checked) = (&replies[1], &replies[2]);
    // The recording write already reports the mismatch beside its own result.
    assert_eq!(text(at(created, &["checks"]), "status"), "red");
    assert_eq!(
        rule_count(at(created, &["checks"]), "DERIVED_MISMATCH", "fail"),
        1
    );
    assert_eq!(text(checked, "outcome"), "model_checked");
    assert_eq!(text(checked, "status"), "red", "{checked:?}");
    assert_eq!(at(checked, &["findings_total"]).unsigned().unwrap(), 1);
    let finding = &list(checked, "findings")[0];
    assert_eq!(
        (text(finding, "rule").as_str(), text(finding, "status").as_str()),
        ("DERIVED_MISMATCH", "fail")
    );
    let elements = list(finding, "elements");
    assert_eq!(elements.len(), 1);
    assert_eq!(
        (text(&elements[0], "id"), text(&elements[0], "name")),
        (TUBE.to_owned(), "tube".to_owned())
    );
    assert_eq!(at(finding, &["measured_mm"]).float().unwrap(), 180.0);
    assert_eq!(at(finding, &["required_mm"]).float().unwrap(), 140.0);
    assert_eq!(at(finding, &["tolerance_mm"]).float().unwrap(), 1.0);
    // The finding carries the rule, the inputs, where they were read from and the record.
    let basis = text(finding, "basis");
    for part in [
        DERIVED,
        "calc rule section-frame",
        "result x_extent_mm",
        "p1=0,0,0; p2=0,0,3000; h=180; b=140",
        &format!("read from: {READ_FROM}"),
        "x extent of the final evaluated body",
    ] {
        assert!(basis.contains(part), "{part} is missing from {basis}");
    }
    let message = text(finding, "message");
    assert!(message.contains("180") && message.contains("140"), "{message}");
    assert_eq!(finding.get("fix").unwrap(), &Json::Null);
    let bounds = list(finding, "bounds");
    assert_eq!(bounds.len(), 2);
    assert_eq!(
        (text(&bounds[0], "name").as_str(), text(&bounds[0], "source").as_str()),
        ("required", "derived")
    );
    assert_eq!(
        (text(&bounds[1], "name").as_str(), text(&bounds[1], "source").as_str()),
        ("extent", "measured")
    );
}

#[rustfmt::skip]
#[test]
fn a_size_the_rule_does_not_derive_is_refused_before_it_is_recorded() {
    let f = Fixture::new();
    let store = f.project();
    let head = format!("--name size --kind derived_requirement --target {TUBE} --axis x");
    let tail = format!("--tolerance-mm 1 --read-from catalogue --new-id {DERIVED}");
    let line = |rule: &str, inputs: &str, result: &str, required: &str| {
        format!("{head} --rule {rule} {inputs} --result {result} --required-mm {required} {tail}")
    };
    let record = |line: String| support::StoreFixture::run_in(&store, "record-create", &words(&line));
    let refused = |line: String, code: &str, part: &str| {
        let (exit, reply) = record(line.clone());
        assert_eq!(exit, 2, "{line}: {reply:?}");
        assert_eq!(text(&reply, "code"), code, "{line}: {reply:?}");
        let message = text(&reply, "message");
        assert!(message.contains(part), "{part} is missing from {message} ({line})");
        reply
    };
    let frame = "--input p1=0,0,0 --input p2=0,0,3000 --input h=180 --input b=140";
    // The hand-made 180 of the issue: the rule derives 140, and the reply names both.
    let reply = refused(line("section-frame", frame, "x_extent_mm", "180"), "INVALID_ARGUMENT", "derives 140 for x_extent_mm from these inputs, not the recorded 180");
    assert_eq!(text(&list(&reply, "diagnostics")[0], "rule"), "section-frame");
    // An input the rule does not take, and one it lacks.
    refused(line("section-frame", &format!("{frame} --input t=5"), "x_extent_mm", "140"), "INVALID_ARGUMENT", "takes no input named t");
    let reply = refused(line("section-frame", "--input p1=0,0,0 --input p2=0,0,3000 --input b=140", "x_extent_mm", "140"), "INVALID_ARGUMENT", "input h is required");
    assert_eq!(list(&list(&reply, "diagnostics")[0], "missing_inputs")[0].string().unwrap(), "h");
    // A result the rule does not give, and one that is no length. A point is no size either:
    // it is recorded with a measure, as the point suites below do.
    refused(line("section-frame", frame, "width_mm", "140"), "INVALID_ARGUMENT", "gives no result named width_mm");
    refused(line("points", "--input p1=0,0,0 --input p2=1,0,0", "angle_deg", "1"), "INVALID_ARGUMENT", "is in deg, not a length in millimetres");
    refused(line("member-station", "--input p1=0,0,15025 --input p2=12000,0,17825 --input h=346 --input station=6000,0,0", "top", "16602.647"), "INVALID_ARGUMENT", "is a point, not a length");
    // A rule that is not pinned, and a number the standard leaves to a design calculation.
    refused(line("sp16-2017-stiffener-thickness", "--input t=10", "thickness_mm", "10"), "NOT_FOUND", "no rule is pinned");
    refused(line("sp16-2017-fillet-weld", "--input t=10 --input T=50 --input joint=double", "min_leg_mm", "10"), "DEPENDENCY_UNAVAILABLE", "design calculation");

    // The command's own admission: the axis, the provenance, the size and the tolerance.
    let (exit, reply) = record(format!("--name size --kind derived_requirement --target {TUBE} --axis q {FRAME} --required-mm 140 --tolerance-mm 1 --read-from catalogue --new-id {DERIVED}"));
    assert_eq!((exit, text(&reply, "code").as_str()), (2, "INVALID_ARGUMENT"));
    assert!(text(&reply, "message").contains("--axis is one of x, y or z"), "{reply:?}");
    let derived = format!("{head} {FRAME} --required-mm 140 --new-id {DERIVED}");
    for (line, part) in [
        (format!("{derived} --tolerance-mm 1"), "needs --read-from"),
        (format!("{derived} --tolerance-mm -1 --read-from catalogue"), "a tolerance is never negative"),
        (format!("{head} {FRAME} --required-mm 0 --tolerance-mm 1 --read-from catalogue --new-id {DERIVED}"), "a derived size is positive"),
    ] {
        let (exit, reply) = record(line);
        assert_eq!(exit, 2, "{reply:?}");
        assert!(text(&reply, "message").contains(part), "{reply:?}");
    }
    let (exit, reply) = record(format!("--name cut --kind corner_cut --target {TUBE} --input h=180"));
    assert_eq!((exit, text(&reply, "message").as_str()), (2, "--input belongs to a derived requirement"));
    // None of it reached the store.
    let (_, listed) = support::StoreFixture::run_in(&store, "record-list", &[]);
    assert!(list(&listed, "records").is_empty(), "{listed:?}");
}

#[rustfmt::skip]
#[test]
fn a_requirement_whose_target_is_no_part_stays_unknown() {
    let f = Fixture::new();
    let store = f.project();
    let ghost = "0199e7a0-0000-7000-8000-0000000000ee";
    let replies = f.script(&store, &[
        derived_line(&store, ghost, "140"),
        Scripted::ok(&words(&format!("check-model --store {store}"))),
    ]);
    let checked = &replies[1];
    assert_eq!(text(checked, "status"), "unknown", "{checked:?}");
    assert_eq!(rule_count(checked, "DERIVED_MISMATCH", "unknown"), 1);
    let finding = &list(checked, "findings")[0];
    assert_eq!(
        (text(finding, "rule").as_str(), text(finding, "status").as_str()),
        ("DERIVED_MISMATCH", "unknown")
    );
    assert_eq!(list(finding, "missing_inputs")[0].string().unwrap(), "target_unresolved");
    assert_eq!(at(finding, &["required_mm"]).float().unwrap(), 140.0);
    assert_eq!(finding.get("measured_mm").unwrap(), &Json::Null);
}

// The recorded derived point (issue 858, contract 15.5): the three point mistakes of the
// issue, each a requirement on the roof.

/// The ids of the parts of the roof, of the cut that trims the post and of its records,
/// pinned so the lines of one script can name them.
const CHORD_R: &str = "0199e7a0-0000-7000-8000-0000000000e1";
const CHORD_L: &str = "0199e7a0-0000-7000-8000-0000000000e2";
const PURLIN: &str = "0199e7a0-0000-7000-8000-0000000000e3";
const POST: &str = "0199e7a0-0000-7000-8000-0000000000e4";
const POST_CUT: &str = "0199e7a0-0000-7000-8000-0000000000e5";
const RECORDS: [&str; 4] = [
    "0199e7a0-0000-7000-8000-0000000000f1",
    "0199e7a0-0000-7000-8000-0000000000f2",
    "0199e7a0-0000-7000-8000-0000000000f3",
    "0199e7a0-0000-7000-8000-0000000000f4",
];

/// The axis of the right chord, as every derivation of the roof reads it.
const AXIS: &str = "--input p1=12000,0,15025 --input p2=0,0,17825";

/// The rule and inputs of the post's end: where its vertical axis meets the chord's underside.
const POST_RULE: &str = "--rule member-intersection --input a1=0,0,15025 --input b1=12000,0,17825 --input h=346 --input a2=6000,0,12000 --input b2=6000,0,17000 --input side=underside";

/// What `calc` derives for the roof: the ridge end of each chord, the top of the right chord
/// at the purlin's station, and the end of the post at the chord's underside.
struct Derived {
    right: [f64; 3],
    left: [f64; 3],
    top: [f64; 3],
    post: [f64; 3],
}

/// The roof of the issue with its four derived points recorded. On the derived numbers the
/// chords end short of the ridge, the purlin rests on the chord, and the post ends at the
/// chord's underside, trimmed flush with it by a plane cut. On the hand-made ones the chords
/// end at the common axis point, the purlin's axis sits 273 cos a instead of 273 / cos a over
/// the chord's axis, and the post runs up to the chord's top line. Returns the store and the
/// derived points, in record order.
fn roof_with_points(f: &Fixture, hand_made: bool) -> (String, Derived) {
    let store = f.project();
    let c = |line: &str| ok(&format!("--store {store} --rule {line}"));
    let slope = scalar(&c(&format!("points {AXIS}")), "cos");
    let sine = scalar(&c(&format!("points {AXIS}")), "sin");
    let end = |side: i32| {
        let line = format!(
            "end-cut --input p1={},0,15025 --input p2=0,0,17825 --input h=346 --input cut=square --input corner=underside",
            12000 * side
        );
        point(&c(&line), "axis_end")
    };
    let top_at = |x: i32| {
        point(
            &c(&format!(
                "member-station {AXIS} --input h=346 --input station={x},0,0"
            )),
            "top",
        )
    };
    let lift = |h: i32| {
        scalar(
            &c(&format!(
                "member-station {AXIS} --input h={h} --input station=6000,0,0"
            )),
            "offset_mm",
        )
    };
    let meets = |side: &str| {
        point(
            &c(&format!(
                "member-intersection --input a1=0,0,15025 --input b1=12000,0,17825 --input h=346 --input a2=6000,0,12000 --input b2=6000,0,17000 --input side={side}"
            )),
            "point",
        )
    };
    let derived = Derived {
        right: end(1),
        left: end(-1),
        top: top_at(6000),
        post: meets("underside"),
    };
    let (eave, inner) = (top_at(12000), top_at(1000));
    let purlin = if hand_made {
        [
            [eave[0], 0.0, 15025.0 + 273.0 * slope],
            [inner[0], 0.0, inner[2] - lift(346) + 273.0 * slope],
        ]
    } else {
        [
            [eave[0], 0.0, eave[2] + lift(200)],
            [inner[0], 0.0, inner[2] + lift(200)],
        ]
    };
    let ridge = [0.0, 0.0, 17825.0];
    let defs = f.script(
        &store,
        &[
            Scripted::ok(&words(&format!(
                "define-material --store {store} --density 7850"
            ))),
            Scripted::ok(&words(&format!(
                "define-profile --store {store} --width 60 --height 200"
            ))),
        ],
    );
    let (steel, section) = (
        text(at(&defs[0], &["definition"]), "digest"),
        text(at(&defs[1], &["definition"]), "digest"),
    );
    let member = |profile: &str, name: &str, new_id: &str, start: [f64; 3], end: [f64; 3]| {
        Scripted::ok(&words(&format!(
            "create-member --store {store} --name {name} --new-id {new_id} {profile} --material-digest {steel} --start {} --end {}",
            place(start),
            place(end)
        )))
    };
    let mut lines = vec![
        member(
            "--profile 35B1",
            "chord_r",
            CHORD_R,
            [12000.0, 0.0, 15025.0],
            if hand_made { ridge } else { derived.right },
        ),
        member(
            "--profile 35B1",
            "chord_l",
            CHORD_L,
            [-12000.0, 0.0, 15025.0],
            if hand_made { ridge } else { derived.left },
        ),
        member(
            &format!("--profile-digest {section}"),
            "purlin",
            PURLIN,
            purlin[0],
            purlin[1],
        ),
        member(
            &format!("--profile-digest {section}"),
            "post",
            POST,
            [6000.0, 0.0, 12000.0],
            if hand_made {
                meets("top")
            } else {
                derived.post
            },
        ),
    ];
    if !hand_made {
        // The post is trimmed flush with the chord's underside: the plane through the derived
        // point, square to the chord's height axis, keeping the side the post lies on.
        lines.push(Scripted::ok(&words(&format!(
            "cut-by-plane --store {store} --id {POST} --operation-id {POST_CUT} --point {} --normal {},0,{} --keep negative",
            place(derived.post),
            sine,
            slope
        ))));
    }
    let record = |index: usize,
                  name: &str,
                  target: &str,
                  measure: &str,
                  rule: &str,
                  result: &str,
                  value: [f64; 3]| {
        Scripted::ok(&words(&format!(
            "record-create --store {store} --name {name} --kind derived_requirement --target {target} \
             --measure {measure} {rule} --result {result} --required-mm {} --tolerance-mm 1 \
             --read-from drawing_sheet_3 --new-id {}",
            place(value),
            RECORDS[index]
        )))
    };
    let right = "--rule end-cut --input p1=12000,0,15025 --input p2=0,0,17825 --input h=346 --input cut=square --input corner=underside";
    let left = "--rule end-cut --input p1=-12000,0,15025 --input p2=0,0,17825 --input h=346 --input cut=square --input corner=underside";
    lines.extend([
        record(
            0,
            "chord_r_end",
            CHORD_R,
            "axis-end",
            right,
            "axis_end",
            derived.right,
        ),
        record(
            1,
            "chord_l_end",
            CHORD_L,
            "axis-end",
            left,
            "axis_end",
            derived.left,
        ),
        record(
            2,
            "purlin_underside",
            PURLIN,
            "underside",
            &format!("--rule member-station {AXIS} --input h=346 --input station=6000,0,0"),
            "top",
            derived.top,
        ),
        record(
            3,
            "post_end",
            POST,
            "axis-end",
            POST_RULE,
            "point",
            derived.post,
        ),
    ]);
    if hand_made {
        lines.push(Scripted::refused(&words(&format!(
            "check-model --store {store}"
        ))));
    } else {
        lines.push(Scripted::ok(&words(&format!(
            "record-list --store {store}"
        ))));
        lines.push(Scripted::ok(&words(&format!(
            "check-model --store {store}"
        ))));
    }
    f.script(&store, &lines);
    (store, derived)
}

#[rustfmt::skip]
#[test]
fn recorded_points_keep_the_derived_roof_green_and_catch_the_hand_made_roof() {
    let f = Fixture::new();
    let (store, derived) = roof_with_points(&f, false);
    let checked = f.check(&store);
    assert_eq!(text(&checked, "status"), "green", "{checked:?}");
    assert_eq!(rule_count(&checked, "DERIVED_MISMATCH", "fail"), 0);
    assert_eq!(rule_count(&checked, "DERIVED_MISMATCH", "unknown"), 0);
    // The numbers the roof was judged on: the ends of the chords 39.311 short of the ridge in
    // plan and 40.367 back along the axis, the chord's top 355.294 above its underside.
    close(derived.right[0], 39.3107);
    close(derived.left[0], -39.3107);
    close(derived.post[2], 16247.353);
    close(derived.top[2] - derived.post[2], 355.294);
    // Each point reads back as it was recorded, with its measure and with no axis or size.
    let (_, listed) = support::StoreFixture::run_in(&store, "record-list", &[]);
    let records = list(&listed, "records");
    assert_eq!(records.len(), 4);
    for (record, (target, measure, wanted)) in records.iter().zip([
        (CHORD_R, "axis-end", derived.right),
        (CHORD_L, "axis-end", derived.left),
        (PURLIN, "underside", derived.top),
        (POST, "axis-end", derived.post),
    ]) {
        assert_eq!((text(record, "target").as_str(), text(record, "measure").as_str()), (target, measure));
        assert_eq!(at(record, &["tolerance_mm"]).float().unwrap(), 1.0);
        assert_eq!(text(record, "read_from"), "drawing_sheet_3");
        assert_eq!(record.get("axis").unwrap(), &Json::Null, "{record:?}");
        assert_eq!(record.get("required_mm").unwrap(), &Json::Null, "{record:?}");
        assert_eq!(floats(record.get("required_point_mm").unwrap()), wanted.to_vec(), "{record:?}");
    }

    // The hand-made roof: every record is one finding with both points and their distance.
    let (store, _) = roof_with_points(&f, true);
    let checked = f.check(&store);
    assert_eq!(text(&checked, "status"), "red", "{checked:?}");
    assert_eq!(rule_count(&checked, "DERIVED_MISMATCH", "fail"), 4, "{checked:?}");
    assert_eq!(rule_count(&checked, "DERIVED_MISMATCH", "unknown"), 0, "{checked:?}");
    for (index, (target, rule, wanted, gap)) in [
        (0, (CHORD_R, "end-cut", derived.right, 40.3667)),
        (1, (CHORD_L, "end-cut", derived.left, 40.3667)),
        (2, (PURLIN, "member-station", derived.top, 14.4745)),
        (3, (POST, "member-intersection", derived.post, 355.294)),
    ] {
        let finding = list(&checked, "findings")
            .iter()
            .find(|finding| text(finding, "rule") == "DERIVED_MISMATCH" && text(&list(finding, "elements")[0], "id") == target)
            .unwrap_or_else(|| panic!("no finding for {target}: {checked:?}"));
        assert_eq!(text(finding, "status"), "fail");
        close(at(finding, &["measured_mm"]).float().unwrap(), gap);
        assert_eq!((at(finding, &["required_mm"]).float().unwrap(), at(finding, &["tolerance_mm"]).float().unwrap()), (0.0, 1.0));
        let (message, basis) = (text(finding, "message"), text(finding, "basis"));
        // The finding names both points, each to a micrometre, and their distance.
        assert!(message.contains(&shown(wanted)) && message.contains("mm from the recorded point"), "{message}");
        for part in [rule, RECORDS[index], "read from: drawing_sheet_3", "final evaluated body"] {
            assert!(basis.contains(part), "{part} is missing from {basis}");
        }
    }
}

#[rustfmt::skip]
#[test]
fn a_point_the_rule_does_not_derive_is_refused_before_it_is_recorded() {
    let f = Fixture::new();
    let store = f.project();
    let end = "--rule end-cut --input p1=12000,0,15025 --input p2=0,0,17825 --input h=346 --input cut=square --input corner=underside --result axis_end";
    let frame = "--rule section-frame --input p1=0,0,0 --input p2=0,0,3000 --input h=180 --input b=140";
    let line = |measure: &str, rule: &str, required: &str| {
        format!("--name point --kind derived_requirement --target {TUBE} {measure} {rule} --required-mm {required} --tolerance-mm 1 --read-from drawing --new-id {DERIVED}")
    };
    let record = |line: String| support::StoreFixture::run_in(&store, "record-create", &words(&line));
    let refused = |line: String, part: &str| {
        let (exit, reply) = record(line.clone());
        assert_eq!((exit, text(&reply, "code").as_str()), (2, "INVALID_ARGUMENT"), "{line}: {reply:?}");
        let message = text(&reply, "message");
        assert!(message.contains(part), "{part} is missing from {message} ({line})");
    };
    // Mistake 4: the common axis point of the two chords is not where the rule puts a chord's end.
    refused(line("--measure axis-end", end, "0,0,17825"), "for axis_end from these inputs, not the recorded 0,0,17825");
    // A size recorded as a point, and a direction, which is neither.
    refused(line("--measure top", &format!("{frame} --result x_extent_mm"), "140,0,0"), "is a length in millimetres, not a point");
    refused(line("--measure top", &format!("{frame} --result width_dir"), "1,0,0"), "is a direction");

    // The command's own admission of a point.
    for (measure, rule, required, part) in [
        ("--measure corner", end, "0,0,17825", "--measure is one of axis-start, axis-end, top or underside"),
        ("--axis x --measure top", end, "0,0,17825", "a point measure takes no --axis"),
        ("--measure top", end, "17815.8275", "--required-mm is a point X,Y,Z"),
        ("--measure axis-end", end, "NaN,0,0", "must be a bounded millimetre value"),
    ] {
        let (exit, reply) = record(line(measure, rule, required));
        assert_eq!(exit, 2, "{reply:?}");
        assert!(text(&reply, "message").contains(part), "{reply:?}");
    }
    let (exit, reply) = record(format!("--name point --kind derived_requirement --target {TUBE} --measure axis-end {end} --tolerance-mm 1 --read-from drawing --new-id {DERIVED}"));
    assert_eq!(exit, 2, "{reply:?}");
    assert!(text(&reply, "message").contains("needs --required-mm"), "{reply:?}");
    // None of it reached the store.
    let (_, listed) = support::StoreFixture::run_in(&store, "record-list", &[]);
    assert!(list(&listed, "records").is_empty(), "{listed:?}");
}

#[rustfmt::skip]
#[test]
fn a_point_the_body_does_not_give_stays_unknown() {
    let f = Fixture::new();
    let store = f.project();
    let steel = material(&f, &store);
    // The recorded point is the rule's own, but its station lies far beside the tube: the
    // vertical line through it meets none of the tube's surfaces.
    let rule = "--rule member-station --input p1=12000,0,15025 --input p2=0,0,17825 --input h=346 --input station=5000,5000,0";
    let aside = point(&ok(&format!("--store {store} {rule}")), "top");
    let line = format!("record-create --store {store} --name aside --kind derived_requirement --target {TUBE} --measure top {rule} --result top --required-mm {} --tolerance-mm 1 --read-from drawing --new-id {DERIVED}", place(aside));
    let replies = f.script(&store, &[
        tube_line(&store, &steel, ""),
        Scripted::ok(&words(&line)),
        Scripted::ok(&words(&format!("check-model --store {store}"))),
    ]);
    let checked = &replies[2];
    assert_eq!(text(checked, "status"), "unknown", "{checked:?}");
    assert_eq!(rule_count(checked, "DERIVED_MISMATCH", "unknown"), 1);
    let finding = &list(checked, "findings")[0];
    assert_eq!((text(finding, "rule").as_str(), text(finding, "status").as_str()), ("DERIVED_MISMATCH", "unknown"));
    assert_eq!(list(finding, "missing_inputs")[0].string().unwrap(), "measure_unresolved");
    assert_eq!(at(finding, &["required_mm"]).float().unwrap(), 0.0);
    assert_eq!(finding.get("measured_mm").unwrap(), &Json::Null);
    let message = text(finding, "message");
    assert!(message.contains("meets no surface") && message.contains(&shown(aside)), "{message}");
}

// The audit of the recorded calculations (issue 858, contract 15.6): `check-calculations` on the
// same stores. `record-create` refuses a stale stored value before anything is stored, so the
// stale and the unjudged verdicts reach the binary through a record edited behind the
// calculator's back and committed by the raw door.

/// The `check-calculations` reply for a store: red exits 2, which is a completed audit.
fn audit(store: &str, extra: &[&str]) -> (i32, Json) {
    let (exit, reply) = support::StoreFixture::run_in(store, "check-calculations", extra);
    assert_eq!(text(&reply, "outcome"), "calculations_checked", "{reply:?}");
    (exit, reply)
}

/// How many records of the scope landed in one bucket of the audit.
fn landed(reply: &Json, bucket: &str) -> u64 {
    at(at(reply, &["coverage"]), &[bucket]).unsigned().unwrap()
}

/// Commits a new head whose layers are the head's with `edit` applied to their text, and no
/// content verification: the raw `commit-revision` door, the way a layer edited outside
/// BeamCraft arrives (contract 15.6).
fn tamper(store: &str, edit: impl Fn(&str, String) -> String) {
    let store = RevisionStore::new(BlobStore::new(store).unwrap());
    let head = store.open().unwrap();
    let content = head.manifest().content();
    let mut ids = IdSource::system();
    let mut entries = Vec::new();
    for entry in content.entries() {
        let original = String::from_utf8(head.layer_bytes(entry.name()).unwrap()).unwrap();
        let edited = edit(entry.name(), original);
        store.blobs().publish(edited.as_bytes()).unwrap();
        entries
            .push(LayerEntry::from_bytes(entry.name(), entry.role(), edited.as_bytes()).unwrap());
    }
    let draft = RevisionDraft {
        project: content.project().clone(),
        workspace: content.workspace().clone(),
        revision: Uuid7::parse(&ids.next_id().unwrap().to_string()).unwrap(),
        op: Uuid7::parse(&ids.next_id().unwrap().to_string()).unwrap(),
        workspace_generation: content.workspace_generation() + 1,
        schema: content.schema(),
        root_layer: content.root_layer().to_owned(),
        entries,
    };
    store
        .commit_with(
            &draft,
            &ExpectedBase::Revision(head.info().revision().clone()),
            None,
            &mut NoFault,
        )
        .unwrap();
}

/// The edit of the stored record: `from` becomes `to` in the authored layer.
fn stored<'a>(from: &'a str, to: &'a str) -> impl Fn(&str, String) -> String + 'a {
    move |name, text| {
        if name == "authored.usda" {
            text.replace(from, to)
        } else {
            text
        }
    }
}

#[rustfmt::skip]
#[test]
fn the_audit_recomputes_the_roof_and_catches_the_hand_made_geometry() {
    let f = Fixture::new();
    let (store, derived) = roof_with_points(&f, false);
    let (exit, audited) = audit(&store, &[]);
    assert_eq!(exit, 0);
    assert_eq!(text(&audited, "status"), "green", "{audited:?}");
    assert_eq!((landed(&audited, "recomputed"), landed(&audited, "stale"), landed(&audited, "unjudged")), (4, 0, 0));
    assert_eq!(rule_count(&audited, "DERIVED_VALUE_STALE", "fail"), 0);
    assert_eq!(rule_count(&audited, "DERIVED_MISMATCH", "fail"), 0);
    assert_eq!(at(&audited, &["findings_total"]).unsigned().unwrap(), 0);
    assert_eq!(audited.get("next_offset").unwrap(), &Json::Null);
    assert_eq!(text(at(&audited, &["scope"]), "mode"), "model");
    assert_eq!(at(at(&audited, &["scope"]), &["records"]).unsigned().unwrap(), 4);
    // Every record is one coverage row, with the part whose dimension it derives.
    let rows = list(at(&audited, &["coverage"]), "records");
    assert_eq!(rows.len(), 4);
    for (row, (record, target)) in rows.iter().zip(RECORDS.iter().zip([CHORD_R, CHORD_L, PURLIN, POST])) {
        assert_eq!((text(row, "id").as_str(), text(row, "target").as_str(), text(row, "bucket").as_str()), (*record, target, "recomputed"));
        assert_eq!(row.get("reason").unwrap(), &Json::Null);
    }
    // The audit names what it leaves to check-model.
    assert!(text(at(&audited, &["coverage"]), "limitations").contains("no clash, completeness, connectivity or corner-cut rule runs here"));

    // The hand-made roof: each stored value is still its rule's own, and the geometry misses it.
    let (store, _) = roof_with_points(&f, true);
    let (exit, audited) = audit(&store, &[]);
    assert_eq!(exit, 2);
    assert_eq!(text(&audited, "status"), "red", "{audited:?}");
    assert_eq!((landed(&audited, "recomputed"), landed(&audited, "stale"), landed(&audited, "unjudged")), (4, 0, 0));
    assert_eq!(rule_count(&audited, "DERIVED_VALUE_STALE", "fail"), 0);
    assert_eq!(rule_count(&audited, "DERIVED_MISMATCH", "fail"), 4);
    assert_eq!(at(&audited, &["findings_total"]).unsigned().unwrap(), 4);
    // check-model on the same roof carries the clashes too; the audit carries none of them.
    let checked = f.check(&store);
    assert!(clashes(&checked) >= 1, "{checked:?}");
    assert!(audited.get("counts").unwrap().get("PART_CLASH").is_err());
    // One finding per record, with the rule, the inputs, the provenance and both values: the
    // same four check-model gives.
    for (index, (target, rule, wanted, gap)) in [
        (0, (CHORD_R, "end-cut", derived.right, 40.3667)),
        (1, (CHORD_L, "end-cut", derived.left, 40.3667)),
        (2, (PURLIN, "member-station", derived.top, 14.4745)),
        (3, (POST, "member-intersection", derived.post, 355.294)),
    ] {
        let finding = list(&audited, "findings")
            .iter()
            .find(|finding| text(&list(finding, "elements")[0], "id") == target)
            .unwrap_or_else(|| panic!("no finding for {target}: {audited:?}"));
        assert_eq!((text(finding, "rule").as_str(), text(finding, "status").as_str()), ("DERIVED_MISMATCH", "fail"));
        // The derived rule's own finding: the target alone, with the record in its basis.
        assert_eq!(list(finding, "elements").len(), 1);
        close(at(finding, &["measured_mm"]).float().unwrap(), gap);
        let (message, basis) = (text(finding, "message"), text(finding, "basis"));
        assert!(message.contains(&shown(wanted)) && message.contains("mm from the recorded point"), "{message}");
        for part in [rule, RECORDS[index], "read from: drawing_sheet_3", "final evaluated body"] {
            assert!(basis.contains(part), "{part} is missing from {basis}");
        }
    }
}

#[rustfmt::skip]
#[test]
fn the_audit_runs_no_clash_rule() {
    let f = Fixture::new();
    let store = f.project();
    let steel = material(&f, &store);
    // A second tube over the first: the two penetrate each other, and the first meets its size.
    let twin = format!("create-member --store {store} --name twin --profile 180x140x6 --material-digest {steel} --start 0,0,100 --end 0,0,3100");
    f.script(&store, &[tube_line(&store, &steel, ""), Scripted::ok(&words(&twin)), derived_line(&store, TUBE, "140")]);
    let checked = f.check(&store);
    assert_eq!(text(&checked, "status"), "red", "{checked:?}");
    assert!(rule_count(&checked, "PART_CLASH", "fail") >= 1, "{checked:?}");
    assert_eq!(rule_count(&checked, "DERIVED_MISMATCH", "fail"), 0);
    // The same store under the audit: a clash is not the audit's, so it is green.
    let (exit, audited) = audit(&store, &[]);
    assert_eq!(exit, 0);
    assert_eq!(text(&audited, "status"), "green", "{audited:?}");
    assert!(audited.get("counts").unwrap().get("PART_CLASH").is_err());
    assert_eq!((landed(&audited, "recomputed"), landed(&audited, "stale"), landed(&audited, "unjudged")), (1, 0, 0));
}

#[rustfmt::skip]
#[test]
fn the_audit_pages_its_findings_and_narrows_to_a_subtree() {
    let f = Fixture::new();
    let (store, _) = roof_with_points(&f, true);
    // A page hides nothing of the whole scope: the status, counts and coverage stay whole.
    let (exit, page) = audit(&store, &["--limit", "1"]);
    assert_eq!(exit, 2);
    assert_eq!(list(&page, "findings").len(), 1);
    assert_eq!(at(&page, &["findings_total"]).unsigned().unwrap(), 4);
    assert_eq!(at(&page, &["next_offset"]).unsigned().unwrap(), 1);
    assert_eq!(rule_count(&page, "DERIVED_MISMATCH", "fail"), 4);
    assert_eq!(landed(&page, "recomputed"), 4);
    let (_, last) = audit(&store, &["--offset", "3", "--limit", "2"]);
    assert_eq!((list(&last, "findings").len(), last.get("next_offset").unwrap()), (1, &Json::Null));
    // The subtree of the post holds its one record; the other three are outside the scope.
    let (exit, scoped) = audit(&store, &["--element", POST]);
    assert_eq!(exit, 2);
    assert_eq!(text(at(&scoped, &["scope"]), "mode"), "element_subtree");
    assert_eq!(text(at(&scoped, &["scope"]), "element"), POST);
    assert_eq!(at(at(&scoped, &["scope"]), &["records"]).unsigned().unwrap(), 1);
    assert_eq!(rule_count(&scoped, "DERIVED_MISMATCH", "fail"), 1);
    assert_eq!(text(&list(at(&scoped, &["coverage"]), "records")[0], "id"), RECORDS[3]);
    // An element the revision does not carry is refused, as under check-model.
    let (exit, reply) = support::StoreFixture::run_in(&store, "check-calculations", &["--element", "0199e7a0-0000-7000-8000-0000000000ee"]);
    assert_eq!((exit, text(&reply, "outcome").as_str()), (2, "rejected"));
    assert!(text(&reply, "message").contains("no such element"), "{reply:?}");
    // The audit names its revision, and reads a retained one by its id.
    let (_, head) = audit(&store, &[]);
    let revision = text(&head, "revision_id");
    let (_, retained) = audit(&store, &["--revision", &revision]);
    assert_eq!(text(&retained, "revision_id"), revision);
    assert_eq!(text(&retained, "status"), "red");
    // A store with no derived requirement audits green and empty, and says so.
    let empty = f.project();
    let (exit, audited) = audit(&empty, &[]);
    assert_eq!((exit, text(&audited, "status").as_str()), (0, "green"));
    assert_eq!(at(at(&audited, &["scope"]), &["records"]).unsigned().unwrap(), 0);
    assert!(text(at(&audited, &["coverage"]), "limitations").contains("no derived requirement is in the scope"));
    // The options are the ones check-model takes.
    let (exit, reply) = support::StoreFixture::run_in(&empty, "check-calculations", &["--no-such-option", "x"]);
    assert_eq!((exit, text(&reply, "message").as_str()), (2, "unknown or repeated option"));
}

#[rustfmt::skip]
#[test]
fn a_record_with_no_body_to_be_judged_on_stays_unknown_under_the_audit() {
    let f = Fixture::new();
    let store = f.project();
    // A target that is no part: the stored value is the rule's own, and no body is judged.
    let ghost = "0199e7a0-0000-7000-8000-0000000000ee";
    f.script(&store, &[derived_line(&store, ghost, "140")]);
    let (exit, audited) = audit(&store, &[]);
    assert_eq!((exit, text(&audited, "status").as_str()), (0, "unknown"), "{audited:?}");
    assert_eq!((landed(&audited, "recomputed"), landed(&audited, "stale"), landed(&audited, "unjudged")), (1, 0, 0));
    assert_eq!(rule_count(&audited, "DERIVED_MISMATCH", "unknown"), 1);
    let finding = &list(&audited, "findings")[0];
    assert_eq!(list(finding, "missing_inputs")[0].string().unwrap(), "target_unresolved");
    assert_eq!(text(&list(finding, "elements")[0], "id"), ghost);
}

#[rustfmt::skip]
#[test]
fn a_stale_stored_value_is_one_stale_finding_and_the_audit_is_red() {
    let f = Fixture::new();
    let store = f.project();
    let steel = material(&f, &store);
    f.script(&store, &[tube_line(&store, &steel, ""), derived_line(&store, TUBE, "140")]);
    // A value the body still meets, so the derived rule stays silent: 140.5 against the rule's
    // 140. The model check is green on it; only the audit sees what the record became.
    tamper(&store, stored("bim:record:requiredMm = 140.0", "bim:record:requiredMm = 140.5"));
    assert_eq!(text(&f.check(&store), "status"), "green");
    let (exit, audited) = audit(&store, &[]);
    assert_eq!(exit, 2);
    assert_eq!(text(&audited, "status"), "red", "{audited:?}");
    assert_eq!(rule_count(&audited, "DERIVED_VALUE_STALE", "fail"), 1);
    assert_eq!(rule_count(&audited, "DERIVED_MISMATCH", "fail"), 0);
    assert_eq!((landed(&audited, "recomputed"), landed(&audited, "stale"), landed(&audited, "unjudged")), (0, 1, 0));
    let row = &list(at(&audited, &["coverage"]), "records")[0];
    assert_eq!((text(row, "id").as_str(), text(row, "bucket").as_str()), (DERIVED, "stale"));
    let finding = &list(&audited, "findings")[0];
    // The target with its label, then the record with its own; both values.
    let elements = list(finding, "elements");
    assert_eq!(elements.len(), 2);
    assert_eq!((text(&elements[0], "id").as_str(), text(&elements[0], "name").as_str()), (TUBE, "tube"));
    assert_eq!((text(&elements[1], "id").as_str(), text(&elements[1], "name").as_str()), (DERIVED, "tube_along_x"));
    assert_eq!(
        (at(finding, &["measured_mm"]).float().unwrap(), at(finding, &["required_mm"]).float().unwrap()),
        (140.0, 140.5)
    );
    let (message, basis) = (text(finding, "message"), text(finding, "basis"));
    assert!(message.contains("140.5 mm") && message.contains("140 mm"), "{message}");
    for part in ["section-frame", "x_extent_mm", "p1=0,0,0; p2=0,0,3000; h=180; b=140", READ_FROM] {
        assert!(basis.contains(part), "{part} is missing from {basis}");
    }
    // The hand-made 180 of the issue: the value is stale, and the body misses it too.
    tamper(&store, stored("bim:record:requiredMm = 140.5", "bim:record:requiredMm = 180.0"));
    let (exit, audited) = audit(&store, &[]);
    assert_eq!(exit, 2);
    assert_eq!(
        (rule_count(&audited, "DERIVED_VALUE_STALE", "fail"), rule_count(&audited, "DERIVED_MISMATCH", "fail"), at(&audited, &["findings_total"]).unsigned().unwrap()),
        (1, 1, 2)
    );
    assert_eq!(landed(&audited, "stale"), 1);
}

#[rustfmt::skip]
#[test]
fn a_record_whose_rule_is_no_longer_pinned_is_unjudged_and_the_audit_is_unknown() {
    let f = Fixture::new();
    let store = f.project();
    let steel = material(&f, &store);
    f.script(&store, &[tube_line(&store, &steel, ""), derived_line(&store, TUBE, "140")]);
    tamper(&store, stored("bim:record:rule = \"section-frame\"", "bim:record:rule = \"stiffener\""));
    let (exit, audited) = audit(&store, &[]);
    assert_eq!(exit, 0);
    assert_eq!(text(&audited, "status"), "unknown", "{audited:?}");
    assert_eq!(rule_count(&audited, "DERIVED_VALUE_STALE", "unknown"), 1);
    // The body still meets the stored value: only the value is unjudged.
    assert_eq!(rule_count(&audited, "DERIVED_MISMATCH", "unknown"), 0);
    assert_eq!((landed(&audited, "recomputed"), landed(&audited, "stale"), landed(&audited, "unjudged")), (0, 0, 1));
    let row = &list(at(&audited, &["coverage"]), "records")[0];
    assert_eq!((text(row, "bucket").as_str(), text(row, "reason").as_str()), ("unjudged", "rule_unpinned"));
    let finding = &list(&audited, "findings")[0];
    assert_eq!(list(finding, "missing_inputs")[0].string().unwrap(), "rule_unpinned");
    // Nothing was measured; the stored value stays the requirement.
    assert_eq!(at(finding, &["required_mm"]).float().unwrap(), 140.0);
    assert_eq!(finding.get("measured_mm").unwrap(), &Json::Null);
    let message = text(finding, "message");
    assert!(message.contains("no rule is pinned") && message.contains("140 mm"), "{message}");
}

// The records the audit reads (issue 858, contract 15.5): an input name with an underscore, so
// the outline of a plate records; and the floor of a recorded tolerance.

/// The ids of a plate and of the derived requirement of its outline, pinned so the lines of
/// one script can name them.
const PLATE: &str = "0199e7a0-0000-7000-8000-0000000000f1";
const OUTLINE: &str = "0199e7a0-0000-7000-8000-0000000000f2";

/// The bolt rows of the plate as `calc` and `record-create` take them: eight bolts at a pitch
/// of 70 from 55 of each end make 600 along a row, and two rows 340 apart and 30 from each
/// edge make 400 across them.
const BOLTS: &str = "--input edge_along=55 --input edge_across=30 --input pitch=70 --input count=8 --input rows=2 --input gauge=340";

/// A plate 400 wide and of the given length: `create-plate` lays its width along X and its
/// length along Y.
fn plate_line(store: &str, material: &str, length: u32) -> Scripted {
    Scripted::ok(&words(&format!(
        "create-plate --store {store} --name plate --new-id {PLATE} --width 400 --length {length} \
         --thickness 12 --material-digest {material}"
    )))
}

/// The `record-create` line of the plate's outline: the 600 the rule derives for `length_mm`,
/// judged as the plate's extent along Y.
fn outline_line(store: &str) -> Scripted {
    Scripted::ok(&words(&format!(
        "record-create --store {store} --name plate_length --kind derived_requirement \
         --target {PLATE} --axis y --rule plate-outline {BOLTS} --result length_mm \
         --required-mm 600 --tolerance-mm 1 --read-from drawing_sheet_5 --new-id {OUTLINE}"
    )))
}

#[rustfmt::skip]
#[test]
fn a_plate_outline_records_with_underscored_inputs_and_is_judged() {
    let f = Fixture::new();
    let store = f.project();
    let steel = material(&f, &store);
    // The agent computes first: the rule gives the plate's length and width from its bolt rows.
    let outline = ok(&format!("--store {store} --rule plate-outline {BOLTS}"));
    close(scalar(&outline, "length_mm"), 600.0);
    close(scalar(&outline, "width_mm"), 400.0);
    let replies = f.script(&store, &[
        plate_line(&store, &steel, 600),
        outline_line(&store),
        Scripted::ok(&words(&format!("record-list --store {store}"))),
    ]);
    // The size records, and the recording write's own summary is green: the body meets it.
    let created = &replies[1];
    assert_eq!(text(created, "outcome"), "record_created");
    assert_eq!(text(at(created, &["checks"]), "status"), "green", "{created:?}");
    // It reads back unchanged, with every input as it was given, underscored names among them.
    let record = derived_record(&replies[2]);
    assert_eq!(
        (text(record, "id").as_str(), text(record, "target").as_str(), text(record, "rule").as_str(), text(record, "result").as_str()),
        (OUTLINE, PLATE, "plate-outline", "length_mm")
    );
    assert_eq!(at(record, &["required_mm"]).float().unwrap(), 600.0);
    let inputs: Vec<&str> = list(record, "inputs").iter().map(|i| i.string().unwrap()).collect();
    assert_eq!(inputs, ["edge_along=55", "edge_across=30", "pitch=70", "count=8", "rows=2", "gauge=340"]);
    // Judged on the plate: green under the check, and recomputed by the audit.
    let checked = f.check(&store);
    assert_eq!(text(&checked, "status"), "green", "{checked:?}");
    assert_eq!(rule_count(&checked, "DERIVED_MISMATCH", "fail"), 0);
    let (exit, audited) = audit(&store, &[]);
    assert_eq!((exit, text(&audited, "status").as_str(), landed(&audited, "recomputed")), (0, "green", 1));

    // The plate was cut 650 long where its bolts need 600: the value is still the rule's own,
    // and the body misses it.
    let other = f.project();
    let steel = material(&f, &other);
    let replies = f.script(&other, &[plate_line(&other, &steel, 650), outline_line(&other)]);
    assert_eq!(text(at(&replies[1], &["checks"]), "status"), "red");
    let checked = f.check(&other);
    assert_eq!(text(&checked, "status"), "red", "{checked:?}");
    assert_eq!(rule_count(&checked, "DERIVED_MISMATCH", "fail"), 1);
    let finding = list(&checked, "findings").iter().find(|finding| text(finding, "rule") == "DERIVED_MISMATCH").unwrap();
    assert_eq!(
        (at(finding, &["measured_mm"]).float().unwrap(), at(finding, &["required_mm"]).float().unwrap()),
        (650.0, 600.0)
    );
    assert_eq!(text(&list(finding, "elements")[0], "id"), PLATE);
    // The finding carries the rule, the inputs as recorded, where they were read from and both.
    let (message, basis) = (text(finding, "message"), text(finding, "basis"));
    assert!(message.contains("650") && message.contains("600"), "{message}");
    for part in [
        OUTLINE,
        "calc rule plate-outline",
        "result length_mm",
        "edge_along=55; edge_across=30; pitch=70; count=8; rows=2; gauge=340",
        "read from: drawing_sheet_5",
        "y extent of the final evaluated body",
    ] {
        assert!(basis.contains(part), "{part} is missing from {basis}");
    }
    // The audit recomputes the value and reports the same mismatch, and no stale record.
    let (exit, audited) = audit(&other, &[]);
    assert_eq!(exit, 2);
    assert_eq!(text(&audited, "status"), "red", "{audited:?}");
    assert_eq!((landed(&audited, "recomputed"), landed(&audited, "stale")), (1, 0));
    assert_eq!((rule_count(&audited, "DERIVED_MISMATCH", "fail"), rule_count(&audited, "DERIVED_VALUE_STALE", "fail")), (1, 0));
}

#[rustfmt::skip]
#[test]
fn a_tolerance_that_can_never_pass_is_refused_and_a_stored_one_still_reads() {
    let f = Fixture::new();
    let store = f.project();
    let steel = material(&f, &store);
    f.script(&store, &[tube_line(&store, &steel, "")]);
    let record = |tolerance: &str| {
        let line = format!("--name tube_along_x --kind derived_requirement --target {TUBE} --axis x {FRAME} --required-mm 140 --tolerance-mm {tolerance} --read-from {READ_FROM} --new-id {DERIVED}");
        support::StoreFixture::run_in(&store, "record-create", &words(&line))
    };
    // At the floor and below it nothing is stored, and the refusal names the floor.
    for tolerance in ["0.25", "0.2", "0"] {
        let (exit, reply) = record(tolerance);
        assert_eq!((exit, text(&reply, "code").as_str()), (2, "INVALID_ARGUMENT"), "{reply:?}");
        assert!(text(&reply, "message").contains("0.25 mm, half the contact tolerance"), "{reply:?}");
    }
    let (_, listed) = support::StoreFixture::run_in(&store, "record-list", &[]);
    assert!(list(&listed, "records").is_empty(), "{listed:?}");
    // Just above the floor the same size records, and the body meets it.
    let (exit, reply) = record("0.3");
    assert_eq!((exit, text(&reply, "outcome").as_str()), (0, "record_created"), "{reply:?}");
    assert_eq!(text(at(&reply, &["checks"]), "status"), "green", "{reply:?}");
    // A record that already carries the floor, committed by the raw door, still reads: the
    // reader admits what is stored, and the check says why the creation does not.
    tamper(&store, stored("bim:record:toleranceMm = 0.3", "bim:record:toleranceMm = 0.25"));
    let (_, listed) = support::StoreFixture::run_in(&store, "record-list", &[]);
    assert_eq!(at(derived_record(&listed), &["tolerance_mm"]).float().unwrap(), 0.25);
    let checked = f.check(&store);
    assert_eq!(text(&checked, "status"), "unknown", "{checked:?}");
    let finding = &list(&checked, "findings")[0];
    assert_eq!((text(finding, "rule").as_str(), text(finding, "status").as_str()), ("DERIVED_MISMATCH", "unknown"));
    assert!(text(finding, "message").contains("stays undecidable"), "{finding:?}");
}
