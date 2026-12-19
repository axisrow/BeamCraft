// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! #858: `calc` through the real binary — the reply and its basis, the refusals, and every
//! geometry rule against what the engine builds: the world bounds of the members it creates
//! and the contact verdicts of `check-model` on the numbers of the issue.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{self, Scripted, at, list, text};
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
    // A result the rule does not give, one that is no length, and one that is a point.
    refused(line("section-frame", frame, "width_mm", "140"), "INVALID_ARGUMENT", "gives no result named width_mm");
    refused(line("points", "--input p1=0,0,0 --input p2=1,0,0", "angle_deg", "1"), "INVALID_ARGUMENT", "is in deg, not a length in millimetres");
    refused(line("member-station", "--input p1=0,0,15025 --input p2=12000,0,17825 --input h=346 --input station=6000,0,0", "top", "16602.647"), "INVALID_ARGUMENT", "is not a single number");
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
