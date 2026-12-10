// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// The shipped India environment holds the real IS 808:2021 nominal dimensions, re-entered by
// hand as our own data; provenance and licence are in `ATTRIBUTION.md` and in the library's own
// metadata. The expected areas and masses in this file are the standard's published values.

//! The regional `india` environment end to end through the real `beamcraft` binary: it is
//! listed with its provenance, a project created with it resolves its designations through the
//! copy in the project folder, the declared catalogue area drives the quantities, and a
//! designation the shipped series does not publish is refused instead of silently substituted.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::support;

use support::{Scripted, at, text};

use beamcraft_json::{Json, Limits};
use std::process::Command;

const ENVIRONMENT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/india/environment.usda"
);
const ACTOR: &str = "0199e7a0-0000-7000-8000-0000000000a5";

struct Fixture {
    shared: support::StoreFixture,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            shared: support::StoreFixture::new("india-environment-tests"),
        };
        std::fs::create_dir(fixture.shared.root.join("models")).unwrap();
        fixture
    }
    fn path(&self, name: &str) -> String {
        self.shared.root.join(name).to_str().unwrap().to_owned()
    }
    fn raw(&self, args: &[&str]) -> (i32, Json) {
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args(args)
            .env_remove("BEAMCRAFT_CONFIG_DIR")
            .output()
            .unwrap();
        let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
        (output.status.code().unwrap(), body)
    }
    fn ok(&self, args: &[&str]) -> Json {
        let (code, body) = self.raw(args);
        assert_eq!(code, 0, "{args:?}: {body:?}");
        body
    }
    fn code(&self, args: &[&str]) -> String {
        let (code, body) = self.raw(args);
        assert_eq!(code, 2, "{args:?}: {body:?}");
        text(&body, "code")
    }
    /// One `run-script` invocation with the same clean environment `raw` gives its spawns:
    /// the store commands amortize the environment copy's library parse into one process
    /// (#738 P7), the commands' own work unchanged.
    fn script(&self, store: &str, lines: &[Scripted]) -> Vec<Json> {
        support::script_lines_without_config(&self.shared.root, store, lines)
    }
}

fn close(got: f64, want: f64, tolerance: f64) {
    assert!((got - want).abs() <= tolerance, "{got} vs {want}");
}

fn num(json: &Json, path: &[&str]) -> f64 {
    at(json, path).float().unwrap()
}

#[test]
fn the_shipped_india_environment_lists_its_sections_and_provenance() {
    let f = Fixture::new();
    let listed = f.ok(&[
        "list-library",
        "--environment",
        ENVIRONMENT,
        "--limit",
        "256",
    ]);
    assert_eq!(text(&listed, "outcome"), "library");
    assert_eq!(text(at(&listed, &["environment"]), "id"), "india");
    assert_eq!(num(&listed, &["entry_count"]), 330.0);
    assert_eq!(at(&listed, &["shadowed"]).array().unwrap().len(), 0);
    let libraries = at(&listed, &["libraries"]).array().unwrap();
    assert_eq!(libraries.len(), 5);
    let info = at(&libraries[0], &["library"]);
    assert_eq!(text(info, "id"), "india-is808-npb-profiles");
    assert_eq!(text(info, "version"), "1");
    assert_eq!(text(info, "licence"), "MPL-2.0");
    assert!(!text(info, "source").is_empty(), "the source is declared");
    assert_eq!(
        text(at(&libraries[1], &["library"]), "id"),
        "india-is808-wpb-100-260-profiles"
    );
    assert_eq!(
        text(at(&libraries[2], &["library"]), "id"),
        "india-is808-wpb-280-900-profiles"
    );
    assert_eq!(
        text(at(&libraries[3], &["library"]), "id"),
        "india-is808-mpc-profiles"
    );
    assert_eq!(
        text(at(&libraries[4], &["library"]), "id"),
        "india-is808-sloping-flange-profiles"
    );
    let entries = at(&listed, &["entries"]).array().unwrap();
    // The listing pages at 256: the first page carries the head of the pack, the rest arrives
    // at --offset 256.
    assert_eq!(entries.len(), 256);
    assert_eq!(num(&listed, &["next_offset"]), 256.0);
    let paged = f.ok(&[
        "list-library",
        "--environment",
        ENVIRONMENT,
        "--limit",
        "64",
        "--offset",
        "256",
    ]);
    assert_eq!(num(&paged, &["entry_count"]), 330.0);
    let rest = at(&paged, &["entries"]).array().unwrap();
    // The second page caps at the 64-entry limit; the tail arrives on a third page.
    assert_eq!(rest.len(), 64);
    let paged3 = f.ok(&[
        "list-library",
        "--environment",
        ENVIRONMENT,
        "--limit",
        "64",
        "--offset",
        "320",
    ]);
    assert_eq!(num(&paged3, &["entry_count"]), 330.0);
    let tail = at(&paged3, &["entries"]).array().unwrap();
    assert_eq!(tail.len(), 10);
    let entries: Vec<&Json> = entries
        .iter()
        .chain(rest.iter())
        .chain(tail.iter())
        .collect();
    let npb300 = entries
        .iter()
        .find(|e| text(e, "designation") == "NPB300x150x42.24")
        .unwrap();
    assert_eq!(text(npb300, "library_id"), "india-is808-npb-profiles");
    assert_eq!(num(npb300, &["parameters_mm", "h"]), 300.0);
    assert_eq!(num(npb300, &["parameters_mm", "tw"]), 7.1);
    let wpb250 = entries
        .iter()
        .find(|e| text(e, "designation") == "WPB250x250x67.22")
        .unwrap();
    assert_eq!(
        text(wpb250, "library_id"),
        "india-is808-wpb-100-260-profiles"
    );
    assert_eq!(num(wpb250, &["parameters_mm", "h"]), 247.0);
    assert_eq!(num(wpb250, &["parameters_mm", "tw"]), 11.0);
    let wpb900 = entries
        .iter()
        .find(|e| text(e, "designation") == "WPB900x300x291.46")
        .unwrap();
    assert_eq!(
        text(wpb900, "library_id"),
        "india-is808-wpb-280-900-profiles"
    );
    assert_eq!(num(wpb900, &["parameters_mm", "h"]), 900.0);
    assert_eq!(num(wpb900, &["parameters_mm", "tw"]), 18.5);
    // The sloping-flange pack ships through the kernel's tapered families: the parameters carry
    // the web s, the mid-leg flange thickness t, both radii and the dimensionless slope k (tan
    // of the printed flange-slope angle over the perpendicular, 8 degrees for the MB series).
    let mb200 = entries
        .iter()
        .find(|e| text(e, "designation") == "MB200")
        .unwrap();
    assert_eq!(
        text(mb200, "library_id"),
        "india-is808-sloping-flange-profiles"
    );
    assert_eq!(num(mb200, &["parameters_mm", "h"]), 200.0);
    assert_eq!(num(mb200, &["parameters_mm", "b"]), 100.0);
    assert_eq!(num(mb200, &["parameters_mm", "s"]), 5.7);
    assert_eq!(num(mb200, &["parameters_mm", "t"]), 10.0);
    assert_eq!(num(mb200, &["parameters_mm", "r"]), 11.0);
    assert_eq!(num(mb200, &["parameters_mm", "r1"]), 5.5);
    let mb200_k = num(mb200, &["parameters_mm", "k"]);
    assert!(
        (mb200_k - 8.0f64.to_radians().tan()).abs() < 1e-12,
        "MB200 slope {mb200_k}"
    );
    assert_eq!(num(mb200, &["area_mm2"]), 3080.0);
    // Toe-fit rows of each series: the deep light beam and the wide beam and column sections
    // whose published toe radius passes their annex-A toe thickness ship through the kernel's
    // spanning toe arc, with the same parameters as every other tapered row.
    let wb250 = entries
        .iter()
        .find(|e| text(e, "designation") == "WB250")
        .unwrap();
    assert_eq!(num(wb250, &["parameters_mm", "h"]), 250.0);
    assert_eq!(num(wb250, &["parameters_mm", "b"]), 200.0);
    assert_eq!(num(wb250, &["parameters_mm", "s"]), 6.7);
    assert_eq!(num(wb250, &["parameters_mm", "t"]), 9.0);
    assert_eq!(num(wb250, &["parameters_mm", "r"]), 10.0);
    assert_eq!(num(wb250, &["parameters_mm", "r1"]), 5.0);
    assert_eq!(num(wb250, &["area_mm2"]), 5200.0);
    let sc250 = entries
        .iter()
        .find(|e| text(e, "designation") == "SC250")
        .unwrap();
    assert_eq!(num(sc250, &["parameters_mm", "h"]), 250.0);
    assert_eq!(num(sc250, &["parameters_mm", "b"]), 250.0);
    assert_eq!(num(sc250, &["parameters_mm", "r"]), 23.0);
    assert_eq!(num(sc250, &["parameters_mm", "r1"]), 11.5);
    assert_eq!(num(sc250, &["area_mm2"]), 10900.0);
    let lb300 = entries
        .iter()
        .find(|e| text(e, "designation") == "LB300")
        .unwrap();
    assert_eq!(num(lb300, &["parameters_mm", "h"]), 300.0);
    assert_eq!(num(lb300, &["parameters_mm", "b"]), 150.0);
    assert_eq!(num(lb300, &["parameters_mm", "s"]), 6.7);
    assert_eq!(num(lb300, &["parameters_mm", "t"]), 9.4);
    assert_eq!(num(lb300, &["parameters_mm", "r"]), 15.0);
    assert_eq!(num(lb300, &["parameters_mm", "r1"]), 7.5);
    assert_eq!(num(lb300, &["area_mm2"]), 4800.0);
    let mc200 = entries
        .iter()
        .find(|e| text(e, "designation") == "MC200")
        .unwrap();
    // The channel series carries the tapered channel parameters (web s, mid-leg flange t, toe
    // r1) instead of the parallel-flange tw/tf.
    assert_eq!(num(mc200, &["parameters_mm", "h"]), 200.0);
    assert_eq!(num(mc200, &["parameters_mm", "s"]), 6.2);
    assert_eq!(num(mc200, &["parameters_mm", "t"]), 11.4);
    assert_eq!(num(mc200, &["parameters_mm", "r1"]), 3.2);
    // The parallel flange channel series carries the channel family's tw/tf instead of the
    // tapered s/t: same depth and web/flange thicknesses as MC200 (the same rolls, spread),
    // a parallel flange and the larger toe radius the taper-free family does not carry.
    let mpc200 = entries
        .iter()
        .find(|e| text(e, "designation") == "MPC200")
        .unwrap();
    assert_eq!(text(mpc200, "library_id"), "india-is808-mpc-profiles");
    assert_eq!(num(mpc200, &["parameters_mm", "h"]), 200.0);
    assert_eq!(num(mpc200, &["parameters_mm", "b"]), 75.0);
    assert_eq!(num(mpc200, &["parameters_mm", "tw"]), 6.2);
    assert_eq!(num(mpc200, &["parameters_mm", "tf"]), 11.4);
    assert_eq!(num(mpc200, &["parameters_mm", "r"]), 11.0);
    assert_eq!(num(mpc200, &["area_mm2"]), 2840.0);
}

#[test]
fn a_project_created_with_the_india_environment_resolves_its_designations() {
    let f = Fixture::new();
    let created = f.ok(&[
        "create-project",
        "--parent",
        &f.path("models"),
        "--name",
        "India Model",
        "--actor-id",
        ACTOR,
        "--config-dir",
        &f.path("config"),
        "--environment",
        "india",
    ]);
    let store = text(at(&created, &["project"]), "path");

    // The designation round rides one process: a designation of the pack resolves through
    // the project's own environment copy, with no --library option naming any file, and
    // every catalogue figure below is the standard's published value.
    let cases: [(&str, &str, &str, &str, f64, f64); 8] = [
        // profile, start, end, kind, catalogue area mm2, mass kg (area x length x 7850 kg/m3).
        // A designation of the sloping-flange beam series: the declared area wins for the
        // quantities and the tapered outline draws without a declared-area warning.
        (
            "NPB300x150x42.24",
            "0,0,0",
            "6000,0,0",
            "beam",
            5380.0,
            253.398,
        ),
        // A second designation, as a 3 m column.
        (
            "NPB100x55x8.10",
            "4000,0,0",
            "4000,0,3000",
            "column",
            1030.0,
            24.2565,
        ),
        ("MB200", "8000,0,0", "14000,0,0", "beam", 3080.0, 145.068),
        // A designation of the sloping-flange channel series.
        ("MC200", "16000,0,0", "22000,0,0", "beam", 2840.0, 133.764),
        // Toe-fit designations of the WB, SC and LB series, whose published toe radius passes
        // the annex-A toe thickness: the member draws through the kernel's spanning toe arc
        // and weighs by the declared catalogue area.
        ("WB250", "24000,0,0", "30000,0,0", "beam", 5200.0, 244.92),
        (
            "SC250",
            "32000,0,0",
            "32000,0,4000",
            "column",
            10900.0,
            342.26,
        ),
        ("LB300", "40000,0,0", "46000,0,0", "beam", 4800.0, 226.08),
        // A designation of the parallel flange channel series: same printed area as MC200,
        // resolved through the channel family.
        ("MPC200", "48000,0,0", "54000,0,0", "beam", 2840.0, 133.764),
    ];
    // A designation the shipped series do not publish is refused, not silently substituted:
    // the MB and MPC series step 250 to 300 without a 275. The bearing piles and the angles
    // are different families and are not shipped either.
    let absent = ["MB275", "MPC275"];
    let member = |profile: &str, kind: &str, start: &str, end: &str| {
        Scripted::ok(&[
            "create-member",
            "--store",
            &store,
            "--kind",
            kind,
            "--start",
            start,
            "--end",
            end,
            "--profile",
            profile,
            "--material",
            "Steel",
        ])
    };
    let mut lines: Vec<Scripted> = cases
        .iter()
        .map(|(profile, start, end, kind, _, _)| member(profile, kind, start, end))
        .collect();
    for designation in absent {
        lines.push(Scripted::refused(&[
            "create-member",
            "--store",
            &store,
            "--kind",
            "beam",
            "--start",
            "0,0,0",
            "--end",
            "6000,0,0",
            "--profile",
            designation,
            "--material",
            "Steel",
        ]));
    }
    let replies = f.script(&store, &lines);
    // Replies 0..cases carry the members, the rest the refusals (the refused lines commit
    // nothing).
    let members_count = cases.len();
    for (index, (profile, _, _, _, area, mass)) in cases.iter().enumerate() {
        let made = &replies[index];
        assert_eq!(text(made, "outcome"), "member_created", "{profile}");
        let q = at(made, &["member", "quantities"]).clone();
        assert_eq!(text(&q, "area_source"), "catalogue", "{profile}");
        assert_eq!(num(&q, &["section_area_mm2"]), *area, "{profile}");
        close(num(&q, &["mass", "kg"]), *mass, 1e-9);
    }
    for (index, designation) in absent.iter().enumerate() {
        assert_eq!(
            text(&replies[members_count + index], "code"),
            "NOT_FOUND",
            "{designation}"
        );
    }

    // The model is self-contained: a fresh process reopens the store and reports the same
    // catalogue figures without the environment being named.
    let inspected = f.ok(&["inspect-elements", "--store", &store]);
    let members = at(&inspected, &["members"]).array().unwrap();
    assert_eq!(members.len(), 8);
    for member in members {
        let stored = at(member, &["stored_quantities"]);
        assert_eq!(text(at(stored, &["volume"]), "freshness"), "current");
        assert_eq!(text(at(stored, &["mass"]), "freshness"), "current");
    }
}

#[test]
fn the_shipped_india_wpb_100_260_library_lists_and_resolves() {
    let f = Fixture::new();
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../environments/india/profiles-is808-wpb-100-260.usda"
    );
    let listed = f.ok(&["list-library", "--library", library, "--limit", "100"]);
    assert_eq!(text(&listed, "outcome"), "library");
    assert_eq!(num(&listed, &["entry_count"]), 52.0);
    let entries = at(&listed, &["entries"]).array().unwrap();
    assert_eq!(entries.len(), 52);
    let wpb250 = entries
        .iter()
        .find(|e| text(e, "designation") == "WPB250x250x67.22")
        .unwrap();
    assert_eq!(num(wpb250, &["area_mm2"]), 8560.0);
    assert_eq!(num(wpb250, &["mass_per_meter_kg"]), 67.22);

    let created = f.ok(&[
        "create-project",
        "--parent",
        &f.path("models"),
        "--name",
        "India WPB Model",
        "--actor-id",
        ACTOR,
        "--config-dir",
        &f.path("config"),
        "--environment",
        "india",
    ]);
    let store = text(at(&created, &["project"]), "path");
    let made = f.ok(&[
        "create-member",
        "--store",
        &store,
        "--kind",
        "beam",
        "--start",
        "0,0,0",
        "--end",
        "6000,0,0",
        "--profile",
        "WPB200x200x61.30",
        "--material",
        "Steel",
    ]);
    assert_eq!(text(&made, "outcome"), "member_created");
    let q = at(&made, &["member", "quantities"]).clone();
    assert_eq!(text(&q, "area_source"), "catalogue");
    assert_eq!(num(&q, &["section_area_mm2"]), 7800.0);
    // 7800 mm2 x 6000 mm x 7850 kg/m3.
    close(num(&q, &["mass", "kg"]), 367.38, 1e-9);
}

#[test]
fn the_shipped_india_wpb_280_900_library_lists_and_resolves() {
    let f = Fixture::new();
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../environments/india/profiles-is808-wpb-280-900.usda"
    );
    let listed = f.ok(&["list-library", "--library", library, "--limit", "100"]);
    assert_eq!(text(&listed, "outcome"), "library");
    assert_eq!(num(&listed, &["entry_count"]), 69.0);
    let entries = at(&listed, &["entries"]).array().unwrap();
    assert_eq!(entries.len(), 69);
    let wpb360 = entries
        .iter()
        .find(|e| text(e, "designation") == "WPB360x300x141.80")
        .unwrap();
    assert_eq!(num(wpb360, &["area_mm2"]), 18000.0);
    assert_eq!(num(wpb360, &["mass_per_meter_kg"]), 141.8);

    let created = f.ok(&[
        "create-project",
        "--parent",
        &f.path("models"),
        "--name",
        "India Deep WPB Model",
        "--actor-id",
        ACTOR,
        "--config-dir",
        &f.path("config"),
        "--environment",
        "india",
    ]);
    let store = text(at(&created, &["project"]), "path");
    let made = f.ok(&[
        "create-member",
        "--store",
        &store,
        "--kind",
        "column",
        "--start",
        "0,0,0",
        "--end",
        "0,0,4000",
        "--profile",
        "WPB900x300x291.46",
        "--material",
        "Steel",
    ]);
    assert_eq!(text(&made, "outcome"), "member_created");
    let q = at(&made, &["member", "quantities"]).clone();
    assert_eq!(text(&q, "area_source"), "catalogue");
    assert_eq!(num(&q, &["section_area_mm2"]), 37100.0);
    // 37100 mm2 x 4000 mm x 7850 kg/m3.
    close(num(&q, &["mass", "kg"]), 1164.94, 1e-9);

    // The printed-erratum masses and the unresolved ghost row are not designations.
    assert_eq!(
        f.code(&[
            "create-member",
            "--store",
            &store,
            "--kind",
            "beam",
            "--start",
            "0,0,0",
            "--end",
            "6000,0,0",
            "--profile",
            "WPB360x300x163.00",
            "--material",
            "Steel"
        ]),
        "NOT_FOUND"
    );
}
