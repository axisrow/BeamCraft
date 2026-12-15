// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// The shipped Canada environment holds the real ASTM A6/A6M-05a W and HP nominal dimensions (the
// standard's own SI column), re-entered by hand as our own data with the Nucor-Yamato catalog as
// the radius source, designated in the metric form the standard prints (W310x60) with the EDI
// inch designation (W12X40) as the alias of the same row; provenance and licence are in
// `ATTRIBUTION.md` and in the library's own metadata. The expected areas and masses in this file
// are the standard's published values.

//! The `canada` environment end to end through the real `beamcraft` binary (#709, profiles
//! slice): it is listed with its provenance beside its material library, a project created
//! with it resolves its metric designations and their inch aliases through the copy in the
//! project folder, the declared catalogue area drives the quantities with a CSA grade as the
//! material, the declared-area warning is reported where the standard's area sits off the
//! outline and is null where the two agree, and a designation the shipped edition does not
//! publish is refused instead of silently substituted.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::support;

use support::{Scripted, at, list, text};

use beamcraft_json::{Json, Limits};
use std::process::Command;

const ENVIRONMENT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/canada/environment.usda"
);
const ACTOR: &str = "0199e7a0-0000-7000-8000-00000000a709";

struct Fixture {
    shared: support::StoreFixture,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            shared: support::StoreFixture::new("canada-environment-tests"),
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
fn the_shipped_canada_environment_lists_its_sections_and_provenance() {
    let f = Fixture::new();
    // The environment lists 577 entries (the ASTM pack's 569 - every row under its metric
    // designation and its inch alias - plus the four CSA-marked sizes of the second pack in
    // both designation forms), over the 256-entry page cap, so the second and third pages
    // complete the listing before the per-entry assertions.
    let listed = f.ok(&[
        "list-library",
        "--environment",
        ENVIRONMENT,
        "--limit",
        "256",
    ]);
    assert_eq!(text(&listed, "outcome"), "library");
    assert_eq!(text(at(&listed, &["environment"]), "id"), "canada");
    assert_eq!(num(&listed, &["entry_count"]), 577.0);
    assert_eq!(at(&listed, &["shadowed"]).array().unwrap().len(), 0);
    // The environment carries two profile libraries beside its material library: the ASTM
    // pack and the CSA-marked pack.
    let libraries = at(&listed, &["libraries"]).array().unwrap();
    assert_eq!(libraries.len(), 2);
    let info = at(&libraries[0], &["library"]);
    assert_eq!(text(info, "id"), "canada-astm-a6-w-hp-profiles");
    assert_eq!(
        text(info, "title"),
        "Canada hot-rolled sections (ASTM A6/A6M: W, HP)"
    );
    assert_eq!(text(info, "version"), "1");
    assert_eq!(text(info, "licence"), "MPL-2.0");
    assert!(!text(info, "source").is_empty(), "the source is declared");
    let csa_info = at(&libraries[1], &["library"]);
    assert_eq!(text(csa_info, "id"), "canada-csa-g4021-profiles");
    assert_eq!(
        text(csa_info, "title"),
        "Canada hot-rolled sections (CSA-marked W shapes)"
    );
    assert_eq!(text(csa_info, "version"), "1");
    assert_eq!(text(csa_info, "licence"), "MPL-2.0");
    assert!(
        !text(csa_info, "source").is_empty(),
        "the source is declared"
    );
    let mut entries = at(&listed, &["entries"]).array().unwrap().to_vec();
    assert_eq!(entries.len(), 256);
    let mut rest = f.ok(&[
        "list-library",
        "--environment",
        ENVIRONMENT,
        "--offset",
        "256",
        "--limit",
        "256",
    ]);
    assert_eq!(num(&rest, &["entry_count"]), 577.0);
    entries.extend(at(&rest, &["entries"]).array().unwrap().iter().cloned());
    rest = f.ok(&[
        "list-library",
        "--environment",
        ENVIRONMENT,
        "--offset",
        "512",
        "--limit",
        "256",
    ]);
    assert_eq!(num(&rest, &["entry_count"]), 577.0);
    entries.extend(at(&rest, &["entries"]).array().unwrap().iter().cloned());
    assert_eq!(entries.len(), 577);
    // Every catalogue figure below is the standard's published SI value; the radius is the
    // Nucor-Yamato catalog's, in millimetres.
    let entry = |designation: &str| {
        entries
            .iter()
            .find(|e| text(e, "designation") == designation)
            .unwrap_or_else(|| panic!("{designation} is not listed"))
    };
    // The metric designation resolves, with the standard's SI values.
    let w310 = entry("W310x60");
    assert_eq!(text(w310, "library_id"), "canada-astm-a6-w-hp-profiles");
    assert_eq!(num(w310, &["parameters_mm", "h"]), 303.0);
    assert_eq!(num(w310, &["parameters_mm", "b"]), 203.0);
    assert_eq!(num(w310, &["parameters_mm", "tw"]), 7.5);
    assert_eq!(num(w310, &["parameters_mm", "tf"]), 13.1);
    assert_eq!(num(w310, &["parameters_mm", "r"]), 19.0);
    assert_eq!(num(w310, &["area_mm2"]), 7610.0);
    assert_eq!(num(w310, &["mass_per_meter_kg"]), 60.0);
    // The standard prints no radius and rounds its SI dimensions, so on part of the rows the
    // declared area sits more than one percent from the closed-form outline even with the
    // catalog radius: reported, never a refusal (owner decision of 2026-10-18). W310x60 sits
    // 1.23 percent off; W610x101 (the USA pack's W24X68) is the widest case.
    let w310_warning = at(w310, &["declared_area_warning"]);
    close(num(w310_warning, &["relative_difference"]), 0.0123, 0.0005);
    let w610 = entry("W610x101");
    let warning = at(w610, &["declared_area_warning"]);
    assert_eq!(num(warning, &["declared_mm2"]), 13000.0);
    close(num(warning, &["relative_difference"]), 0.0431, 0.001);
    assert_eq!(num(warning, &["threshold"]), 0.01);
    assert_eq!(num(warning, &["threshold_percent"]), 1.0);
    // Where the standard's area and the outline agree within one percent the warning is null.
    assert_eq!(
        entry("W1100x499").get("declared_area_warning").unwrap(),
        &Json::Null
    );
    // A shape the catalog does not roll carries a sharp corner: radius zero.
    assert_eq!(num(entry("W100x19.3"), &["parameters_mm", "r"]), 0.0);
    // The bearing-pile series rides the same library as i_shape rows.
    let hp360 = entry("HP360x174");
    assert_eq!(text(hp360, "library_id"), "canada-astm-a6-w-hp-profiles");
    assert_eq!(num(hp360, &["parameters_mm", "h"]), 361.0);
    assert_eq!(num(hp360, &["parameters_mm", "b"]), 378.0);
    assert_eq!(num(hp360, &["area_mm2"]), 22200.0);
    assert_eq!(num(hp360, &["mass_per_meter_kg"]), 174.0);
    // The W 36 X 800 designation cell prints its area before its weight in both public copies;
    // the row is read from its metric designation W920 X 1191.
    let w920 = entry("W920x1191");
    assert_eq!(num(w920, &["area_mm2"]), 152500.0);
    assert_eq!(num(w920, &["mass_per_meter_kg"]), 1191.0);
    assert_eq!(num(w920, &["parameters_mm", "r"]), 0.0);
    // The CSA-marked pack answers beside the ASTM one: the four sizes the Nucor-Yamato
    // catalog marks CSA, in both designation forms, with the catalog's own SI values and the
    // widest declared-area warning the shipped packs carry (its area column sits below the
    // closed form of its own dimensions at its own theoretical radius).
    let csa = entry("W460x61");
    assert_eq!(text(csa, "library_id"), "canada-csa-g4021-profiles");
    assert_eq!(num(csa, &["parameters_mm", "h"]), 450.0);
    assert_eq!(num(csa, &["parameters_mm", "b"]), 189.0);
    assert_eq!(num(csa, &["parameters_mm", "tw"]), 8.1);
    assert_eq!(num(csa, &["parameters_mm", "tf"]), 10.8);
    assert_eq!(num(csa, &["parameters_mm", "r"]), 15.0);
    assert_eq!(num(csa, &["area_mm2"]), 7660.0);
    assert_eq!(num(csa, &["mass_per_meter_kg"]), 61.0);
    let csa_warning = at(csa, &["declared_area_warning"]);
    assert_eq!(num(csa_warning, &["declared_mm2"]), 7660.0);
    close(num(csa_warning, &["relative_difference"]), 0.01105, 0.0005);
    let w610x84 = entry("W24X56");
    assert_eq!(text(w610x84, "library_id"), "canada-csa-g4021-profiles");
    assert_eq!(num(w610x84, &["area_mm2"]), 10600.0);
    assert_eq!(num(w610x84, &["mass_per_meter_kg"]), 84.0);
    close(
        num(
            at(w610x84, &["declared_area_warning"]),
            &["relative_difference"],
        ),
        0.0548,
        0.0005,
    );
}

#[test]
fn a_project_created_with_the_canada_environment_resolves_its_designations() {
    let f = Fixture::new();
    let created = f.ok(&[
        "create-project",
        "--parent",
        &f.path("models"),
        "--name",
        "Canada Model",
        "--actor-id",
        ACTOR,
        "--config-dir",
        &f.path("config"),
        "--environment",
        "canada",
    ]);
    let store = text(at(&created, &["project"]), "path");
    assert!(
        std::path::Path::new(&store)
            .join("environment")
            .join("profiles-astm-a6-w-hp.usda")
            .is_file(),
        "the project copy holds the ASTM A6/A6M W and HP library"
    );
    assert!(
        std::path::Path::new(&store)
            .join("environment")
            .join("profiles-csa-g4021.usda")
            .is_file(),
        "the project copy holds the CSA-marked library"
    );

    // The designation round rides one process: a metric designation of the pack and its inch
    // alias both resolve through the project's own environment copy, with no --library option
    // naming any file, and every catalogue figure below is the standard's published value.
    // The W-shape grade 350W of the environment's material library is the material of the
    // first member, the neutral Steel of the others; all weigh with 7850 kg/m3.
    // kind, start, end, profile, material, catalogue area mm2, mass kg (area x length x 7850).
    type Designation = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        f64,
        f64,
    );
    let cases: [Designation; 7] = [
        (
            "beam", "0,0,0", "6000,0,0", "W310x60", "350W", 7610.0, 358.431,
        ),
        (
            "column",
            "4000,0,0",
            "4000,0,4000",
            "W12X40",
            "Steel",
            7610.0,
            238.954,
        ),
        // The sharp-corner row: no catalog radius, the declared area still wins.
        (
            "beam",
            "8000,0,0",
            "10000,0,0",
            "W100x19.3",
            "Steel",
            2470.0,
            38.779,
        ),
        (
            "column",
            "12000,0,0",
            "12000,0,6000",
            "HP360x174",
            "Steel",
            22200.0,
            1045.62,
        ),
        // The one ambiguous designation of the declared edition (-05a prints W920 X 345 for
        // two distinct rows) resolves to the row the table prints first, the W36X231 geometry.
        (
            "column",
            "16000,0,0",
            "16000,0,3000",
            "W920x345",
            "Steel",
            44200.0,
            1040.91,
        ),
        // The CSA-marked pack answers beside the ASTM one: a metric designation and an inch
        // alias of the Nucor-Yamato catalog's CSA sizes, the weldable CSA grade of the same
        // environment as the first member's material.
        (
            "beam",
            "0,6000,0",
            "6000,6000,0",
            "W460x61",
            "350W",
            7660.0,
            360.786,
        ),
        (
            "column",
            "4000,6000,0",
            "4000,6000,4000",
            "W24X56",
            "Steel",
            10600.0,
            332.84,
        ),
    ];
    // A designation the shipped packs do not publish is refused, not silently substituted:
    // no jumbo shape of the newer editions of the standard (W44X408, HP16X183), no other
    // shape family of the same annex (S24X121), not the CISC-rounded mass spelling (W310x39:
    // CISC is not a source, and no admitted source prints it - the catalog's page prints
    // W310x38.7), not the capital-X spelling of a metric form (W310X60, W460X61) and not a
    // lower-case spelling of an alias (W12x40): the packs name their rows in the metric form
    // their sources print (lowercase separator, no spaces) and the EDI inch aliases exactly
    // as the USA pack spells them.
    let absent = [
        "W44X408", "HP16X183", "S24X121", "W310x39", "W310X60", "W460X61", "IPE300",
    ];
    let member = |profile: &str, kind: &str, start: &str, end: &str, material: &str| {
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
            material,
        ])
    };
    let mut lines: Vec<Scripted> = cases
        .iter()
        .map(|(kind, start, end, profile, material, _, _)| {
            member(profile, kind, start, end, material)
        })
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
    // Replies 0..7 carry the members, 7..14 the refusals (the refused lines commit nothing).
    for (index, (_, _, _, profile, _, area, mass)) in cases.iter().enumerate() {
        let made = &replies[index];
        assert_eq!(text(made, "outcome"), "member_created", "{profile}");
        let q = at(made, &["member", "quantities"]).clone();
        assert_eq!(text(&q, "area_source"), "catalogue", "{profile}");
        assert_eq!(num(&q, &["section_area_mm2"]), *area, "{profile}");
        close(num(&q, &["mass", "kg"]), *mass, 1e-9);
    }
    for (index, designation) in absent.iter().enumerate() {
        assert_eq!(
            text(&replies[7 + index], "code"),
            "NOT_FOUND",
            "{designation}"
        );
    }
    // The spent designations leave the picker list; the others stay offered, beside the
    // nineteen generic profiles of the `blank` fallback layer every chain reaches. The
    // listing is read in its own process: it carries every environment profile.
    let listed = f.ok(&["definitions", "--store", &store]);
    let offered = list(&listed, "environment_profiles");
    assert_eq!(offered.len(), 589);
    assert!(
        offered.iter().all(|p| text(p, "designation") != "W310x60"),
        "the spent designation is no longer offered"
    );
    assert!(
        offered.iter().all(|p| text(p, "designation") != "W12X40"),
        "the spent alias is no longer offered either"
    );
    assert!(
        offered.iter().any(|p| text(p, "designation") == "W310x52"),
        "an unspent designation of the pack is offered"
    );
    assert!(
        offered.iter().any(|p| text(p, "designation") == "W610x91"),
        "an unspent CSA-marked designation is offered"
    );

    // The model is self-contained: a fresh process reopens the store and reports the same
    // catalogue figures without the environment being named.
    let inspected = f.ok(&["inspect-elements", "--store", &store]);
    let members = at(&inspected, &["members"]).array().unwrap();
    assert_eq!(members.len(), 7);
    for member in members {
        let stored = at(member, &["stored_quantities"]);
        assert_eq!(text(at(stored, &["volume"]), "freshness"), "current");
        assert_eq!(text(at(stored, &["mass"]), "freshness"), "current");
    }
}
