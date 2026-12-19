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
