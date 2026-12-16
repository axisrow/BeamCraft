// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// The shipped USA environment holds the real ASTM A6/A6M-05a W, HP, S, C, MC and L nominal
// dimensions (the standard's own SI column), re-entered by hand as our own data, with the
// Nucor-Yamato catalog as the radius source and the row cross-check (for the L and MC shapes
// also the designation form and the availability filter, the owner decisions of 2026-12-11
// and 2026-12-15); provenance and licence are in `ATTRIBUTION.md` and in the libraries' own
// metadata. The expected areas and masses in this file are the standard's published values.

//! The `usa` environment end to end through the real `beamcraft` binary (#708, profiles
//! slice): it is listed with its provenance beside its material library, a project created
//! with it resolves its designations through the copy in the project folder, the declared
//! catalogue area drives the quantities with an ASTM grade as the material, the declared-area
//! warning is reported where the standard's area sits off the outline and is null where the
//! two agree, and a designation the shipped edition does not publish is refused instead of
//! silently substituted.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::support;

use support::{Scripted, at, list, text};

use beamcraft_json::{Json, Limits};
use std::process::Command;

const ENVIRONMENT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/usa/environment.usda"
);
const ACTOR: &str = "0199e7a0-0000-7000-8000-00000000a708";

struct Fixture {
    shared: support::StoreFixture,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            shared: support::StoreFixture::new("usa-environment-tests"),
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
fn the_shipped_usa_environment_lists_its_sections_and_provenance() {
    let f = Fixture::new();
    // The environment lists 376 entries, over the 256-entry page cap, so the second page
    // completes the listing before the per-entry assertions.
    let listed = f.ok(&[
        "list-library",
        "--environment",
        ENVIRONMENT,
        "--limit",
        "256",
    ]);
    assert_eq!(text(&listed, "outcome"), "library");
    assert_eq!(text(at(&listed, &["environment"]), "id"), "usa");
    assert_eq!(num(&listed, &["entry_count"]), 376.0);
    assert_eq!(at(&listed, &["shadowed"]).array().unwrap().len(), 0);
    // The environment carries four profile libraries beside its material library, in the
    // order its file lists them: the S and C shapes first, the W and HP shapes second, the
    // L shapes the Nucor-Yamato catalog rolls third, the MC shapes the same catalog rolls
    // fourth.
    let libraries = at(&listed, &["libraries"]).array().unwrap();
    assert_eq!(libraries.len(), 4);
    let sc_info = at(&libraries[0], &["library"]);
    assert_eq!(text(sc_info, "id"), "usa-astm-a6-s-c-profiles");
    assert_eq!(
        text(sc_info, "title"),
        "USA hot-rolled sections (ASTM A6/A6M: S, C)"
    );
    assert_eq!(text(sc_info, "version"), "1");
    assert_eq!(text(sc_info, "licence"), "MPL-2.0");
    assert!(
        !text(sc_info, "source").is_empty(),
        "the source is declared"
    );
    let info = at(&libraries[1], &["library"]);
    assert_eq!(text(info, "id"), "usa-astm-a6-w-hp-profiles");
    assert_eq!(
        text(info, "title"),
        "USA hot-rolled sections (ASTM A6/A6M: W, HP)"
    );
    assert_eq!(text(info, "version"), "1");
    assert_eq!(text(info, "licence"), "MPL-2.0");
    assert!(!text(info, "source").is_empty(), "the source is declared");
    let l_info = at(&libraries[2], &["library"]);
    assert_eq!(text(l_info, "id"), "usa-astm-a6-l-profiles");
    assert_eq!(
        text(l_info, "title"),
        "USA hot-rolled sections (ASTM A6/A6M: L)"
    );
    assert_eq!(text(l_info, "version"), "1");
    assert_eq!(text(l_info, "licence"), "MPL-2.0");
    assert!(!text(l_info, "source").is_empty(), "the source is declared");
    let mc_info = at(&libraries[3], &["library"]);
    assert_eq!(text(mc_info, "id"), "usa-astm-a6-mc-profiles");
    assert_eq!(
        text(mc_info, "title"),
        "USA hot-rolled sections (ASTM A6/A6M: MC)"
    );
    assert_eq!(text(mc_info, "version"), "1");
    assert_eq!(text(mc_info, "licence"), "MPL-2.0");
    assert!(
        !text(mc_info, "source").is_empty(),
        "the source is declared"
    );
    let mut entries = at(&listed, &["entries"]).array().unwrap().to_vec();
    assert_eq!(entries.len(), 256);
    let rest = f.ok(&[
        "list-library",
        "--environment",
        ENVIRONMENT,
        "--offset",
        "256",
        "--limit",
        "256",
    ]);
    assert_eq!(num(&rest, &["entry_count"]), 376.0);
    entries.extend(at(&rest, &["entries"]).array().unwrap().iter().cloned());
    assert_eq!(entries.len(), 376);
    // Every catalogue figure below is the standard's published SI value; the radius is the
    // Nucor-Yamato catalog's, in millimetres.
    let entry = |designation: &str| {
        entries
            .iter()
            .find(|e| text(e, "designation") == designation)
            .unwrap_or_else(|| panic!("{designation} is not listed"))
    };
    // The S and C shapes of the second library ride the tapered families with the printed
    // 16 2/3 percent slope (k = 1/6) and a sharp toe; the root radius is the catalog's.
    let s24 = entry("S24X121");
    assert_eq!(text(s24, "library_id"), "usa-astm-a6-s-c-profiles");
    assert_eq!(num(s24, &["parameters_mm", "h"]), 622.0);
    assert_eq!(num(s24, &["parameters_mm", "b"]), 204.0);
    assert_eq!(num(s24, &["parameters_mm", "s"]), 20.3);
    assert_eq!(num(s24, &["parameters_mm", "t"]), 27.7);
    assert_eq!(num(s24, &["parameters_mm", "r"]), 19.0);
    assert_eq!(num(s24, &["parameters_mm", "r1"]), 0.0);
    close(num(s24, &["parameters_mm", "k"]), 1.0 / 6.0, 1e-12);
    assert_eq!(num(s24, &["area_mm2"]), 23000.0);
    assert_eq!(num(s24, &["mass_per_meter_kg"]), 180.0);
    assert_eq!(s24.get("declared_area_warning").unwrap(), &Json::Null);
    let c15 = entry("C15X50");
    assert_eq!(text(c15, "library_id"), "usa-astm-a6-s-c-profiles");
    assert_eq!(num(c15, &["parameters_mm", "h"]), 381.0);
    assert_eq!(num(c15, &["parameters_mm", "b"]), 94.0);
    assert_eq!(num(c15, &["parameters_mm", "s"]), 18.2);
    assert_eq!(num(c15, &["parameters_mm", "t"]), 16.5);
    assert_eq!(num(c15, &["parameters_mm", "r"]), 13.0);
    assert_eq!(num(c15, &["area_mm2"]), 9480.0);
    assert_eq!(num(c15, &["mass_per_meter_kg"]), 74.0);
    // A shape the catalog does not roll carries a sharp corner: radius zero.
    assert_eq!(num(entry("S4X9.5"), &["parameters_mm", "r"]), 0.0);
    assert_eq!(num(entry("C3X3.5"), &["parameters_mm", "r"]), 0.0);
    // The small sharp-corner rows carry the declared-area warning; C3X3.5 is the widest case.
    let c3 = entry("C3X3.5");
    let warning = at(c3, &["declared_area_warning"]);
    assert_eq!(num(warning, &["declared_mm2"]), 665.0);
    close(num(warning, &["relative_difference"]), 0.0424, 0.001);
    assert_eq!(num(warning, &["threshold"]), 0.01);
    assert_eq!(num(warning, &["threshold_percent"]), 1.0);
    let w44 = entry("W44X335");
    assert_eq!(text(w44, "library_id"), "usa-astm-a6-w-hp-profiles");
    assert_eq!(num(w44, &["parameters_mm", "h"]), 1118.0);
    assert_eq!(num(w44, &["parameters_mm", "b"]), 405.0);
    assert_eq!(num(w44, &["parameters_mm", "tw"]), 26.0);
    assert_eq!(num(w44, &["parameters_mm", "tf"]), 45.0);
    assert_eq!(num(w44, &["parameters_mm", "r"]), 30.0);
    assert_eq!(num(w44, &["area_mm2"]), 63500.0);
    assert_eq!(num(w44, &["mass_per_meter_kg"]), 499.0);
    // Where the standard's area and the outline agree within one percent the warning is null.
    assert_eq!(w44.get("declared_area_warning").unwrap(), &Json::Null);
    // The standard prints no radius and rounds its SI dimensions, so on part of the rows the
    // declared area sits more than one percent from the closed-form outline even with the
    // catalog radius: reported, never a refusal (owner decision of 2026-10-18). W24X68 is the
    // widest case.
    let w24 = entry("W24X68");
    let warning = at(w24, &["declared_area_warning"]);
    assert_eq!(num(warning, &["declared_mm2"]), 13000.0);
    close(num(warning, &["relative_difference"]), 0.0431, 0.001);
    assert_eq!(num(warning, &["threshold"]), 0.01);
    assert_eq!(num(warning, &["threshold_percent"]), 1.0);
    // A shape the catalog does not roll carries a sharp corner: radius zero.
    assert_eq!(num(entry("W4X13"), &["parameters_mm", "r"]), 0.0);
    // The bearing-pile series rides the same library as i_shape rows.
    let hp14 = entry("HP14X117");
    assert_eq!(text(hp14, "library_id"), "usa-astm-a6-w-hp-profiles");
    assert_eq!(num(hp14, &["parameters_mm", "h"]), 361.0);
    assert_eq!(num(hp14, &["parameters_mm", "b"]), 378.0);
    assert_eq!(num(hp14, &["area_mm2"]), 22200.0);
    assert_eq!(num(hp14, &["mass_per_meter_kg"]), 174.0);
    // The W 36 X 800 designation cell prints its area before its weight in both public copies;
    // the row is read from its metric designation W920 X 1191.
    let w36 = entry("W36X800");
    assert_eq!(num(w36, &["area_mm2"]), 152500.0);
    assert_eq!(num(w36, &["mass_per_meter_kg"]), 1191.0);
    assert_eq!(num(w36, &["parameters_mm", "r"]), 0.0);
    // The L shapes ride the third library as angle rows, named the way the Nucor-Yamato
    // catalog's metric pages spell them, with the catalog's fillet radius; the declared area
    // and the nominal mass are the standard's SI values.
    let l286 = entry("L203x203x28.6");
    assert_eq!(text(l286, "library_id"), "usa-astm-a6-l-profiles");
    assert_eq!(num(l286, &["parameters_mm", "h"]), 203.0);
    assert_eq!(num(l286, &["parameters_mm", "b"]), 203.0);
    assert_eq!(num(l286, &["parameters_mm", "t"]), 28.6);
    assert_eq!(num(l286, &["parameters_mm", "r"]), 16.0);
    assert_eq!(num(l286, &["area_mm2"]), 10800.0);
    assert_eq!(num(l286, &["mass_per_meter_kg"]), 84.7);
    assert_eq!(l286.get("declared_area_warning").unwrap(), &Json::Null);
    // An unequal-leg row of the same library; the two thinnest 203 x 102 rows sit just over
    // the one-percent declared-area bound and carry the warning.
    let l152 = entry("L203x152x12.7");
    assert_eq!(text(l152, "library_id"), "usa-astm-a6-l-profiles");
    assert_eq!(num(l152, &["parameters_mm", "h"]), 203.0);
    assert_eq!(num(l152, &["parameters_mm", "b"]), 152.0);
    assert_eq!(num(l152, &["parameters_mm", "t"]), 12.7);
    assert_eq!(num(l152, &["parameters_mm", "r"]), 13.0);
    assert_eq!(num(l152, &["area_mm2"]), 4350.0);
    assert_eq!(num(l152, &["mass_per_meter_kg"]), 34.1);
    let l127 = entry("L203x102x12.7");
    let warning = at(l127, &["declared_area_warning"]);
    assert_eq!(num(warning, &["declared_mm2"]), 3710.0);
    close(num(warning, &["relative_difference"]), 0.0103, 0.001);
    assert_eq!(num(warning, &["threshold"]), 0.01);
    assert_eq!(num(warning, &["threshold_percent"]), 1.0);
    // The MC shapes ride the fourth library as parallel-flange channel rows, named the way
    // the Nucor-Yamato catalog's metric pages spell them, with the catalog's fillet radius
    // and no slope (the catalog's notes state the MC slope varies and no admitted source
    // prints it per row); the closed form stays inside the one-percent declared-area bound
    // on every row, so the warning is null.
    let mc86 = entry("MC460x86");
    assert_eq!(text(mc86, "library_id"), "usa-astm-a6-mc-profiles");
    assert_eq!(num(mc86, &["parameters_mm", "h"]), 457.0);
    assert_eq!(num(mc86, &["parameters_mm", "b"]), 107.0);
    assert_eq!(num(mc86, &["parameters_mm", "tw"]), 17.8);
    assert_eq!(num(mc86, &["parameters_mm", "tf"]), 15.9);
    assert_eq!(num(mc86, &["parameters_mm", "r"]), 16.0);
    assert_eq!(num(mc86, &["area_mm2"]), 11000.0);
    assert_eq!(num(mc86, &["mass_per_meter_kg"]), 86.0);
    assert_eq!(mc86.get("declared_area_warning").unwrap(), &Json::Null);
    let mc46 = entry("MC310x46");
    assert_eq!(text(mc46, "library_id"), "usa-astm-a6-mc-profiles");
    assert_eq!(num(mc46, &["parameters_mm", "h"]), 305.0);
    assert_eq!(num(mc46, &["parameters_mm", "b"]), 93.0);
    assert_eq!(num(mc46, &["parameters_mm", "tw"]), 9.4);
    assert_eq!(num(mc46, &["parameters_mm", "tf"]), 17.8);
    assert_eq!(num(mc46, &["parameters_mm", "r"]), 13.0);
    assert_eq!(num(mc46, &["area_mm2"]), 5890.0);
    assert_eq!(num(mc46, &["mass_per_meter_kg"]), 46.0);
    assert_eq!(mc46.get("declared_area_warning").unwrap(), &Json::Null);
}

#[test]
fn a_project_created_with_the_usa_environment_resolves_its_designations() {
    let f = Fixture::new();
    let created = f.ok(&[
        "create-project",
        "--parent",
        &f.path("models"),
        "--name",
        "USA Model",
        "--actor-id",
        ACTOR,
        "--config-dir",
        &f.path("config"),
        "--environment",
        "usa",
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
            .join("profiles-astm-a6-s-c.usda")
            .is_file(),
        "the project copy holds the ASTM A6/A6M S and C library"
    );
    assert!(
        std::path::Path::new(&store)
            .join("environment")
            .join("profiles-astm-a6-l.usda")
            .is_file(),
        "the project copy holds the ASTM A6/A6M L library"
    );
    assert!(
        std::path::Path::new(&store)
            .join("environment")
            .join("profiles-astm-a6-mc.usda")
            .is_file(),
        "the project copy holds the ASTM A6/A6M MC library"
    );

    // The designation round rides one process: a designation of the pack resolves through
    // the project's own environment copy, with no --library option naming any file, and
    // every catalogue figure below is the standard's published value. The W-shape grade
    // A992 of the environment's material library is the material of the first member, the
    // neutral Steel of the others; both weigh with 7850 kg/m3.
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
    let cases: [Designation; 10] = [
        (
            "beam", "0,0,0", "6000,0,0", "W12X40", "A992", 7610.0, 358.431,
        ),
        (
            "column",
            "4000,0,0",
            "4000,0,4000",
            "W44X335",
            "Steel",
            63500.0,
            1993.9,
        ),
        // The sharp-corner row: no catalog radius, the declared area still wins.
        (
            "beam",
            "8000,0,0",
            "10000,0,0",
            "W4X13",
            "Steel",
            2470.0,
            38.779,
        ),
        (
            "column",
            "12000,0,0",
            "12000,0,6000",
            "HP14X117",
            "Steel",
            22200.0,
            1045.62,
        ),
        (
            "column",
            "16000,0,0",
            "16000,0,3000",
            "HP8X36",
            "Steel",
            6840.0,
            161.082,
        ),
        // The second library: a tapered_i S beam and a tapered_c C column, both with the
        // catalog radius, weigh from the same declared areas.
        (
            "beam",
            "20000,0,0",
            "26000,0,0",
            "S12X50",
            "Steel",
            9480.0,
            446.508,
        ),
        (
            "column",
            "28000,0,0",
            "28000,0,3000",
            "C15X50",
            "Steel",
            9480.0,
            223.254,
        ),
        // The third library: an unequal-leg angle beam and the thinnest 203 x 102 column,
        // one of the two rows whose declared area sits just over one percent off the
        // outline; the declared catalogue area still drives the quantities.
        (
            "beam",
            "32000,0,0",
            "38000,0,0",
            "L203x152x12.7",
            "Steel",
            4350.0,
            204.885,
        ),
        (
            "column",
            "40000,0,0",
            "40000,0,3000",
            "L203x102x12.7",
            "Steel",
            3710.0,
            87.3705,
        ),
        // The fourth library: the heaviest MC column of the catalog's metric names, with
        // the declared area driving the quantities as everywhere else.
        (
            "column",
            "44000,0,0",
            "44000,0,3000",
            "MC460x86",
            "Steel",
            11000.0,
            259.05,
        ),
    ];
    // A designation the environment does not ship is refused, not silently substituted: no
    // jumbo shape of the newer editions of the standard (W44X408, HP16X183), no M shape of
    // the same annex (the catalog rolls none, so the pack ships no M row), no inch or other
    // non-catalog spelling of an MC or L shape (the packs name their rows in the catalog's
    // metric form only), no MC size the catalog does not roll (availability is the
    // catalog's), no non-catalog L size or thickness, and not the metric designation of a
    // shipped W row either (W1100X499).
    let absent = [
        "W44X408",
        "HP16X183",
        "M12X11.6",
        "MC18X58",
        "MC250x61.2",
        "L8X8X1",
        "L203X203X28.6",
        "L152x152x12.7",
        "L203x203x19",
        "W1100X499",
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
    // Replies 0..10 carry the members, 10..20 the refusals (the refused lines commit nothing).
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
            text(&replies[10 + index], "code"),
            "NOT_FOUND",
            "{designation}"
        );
    }
    // The spent designations leave the picker list; the other 366 stay offered, beside the
    // nineteen generic profiles of the `blank` fallback layer every chain reaches. The listing
    // is read in its own process: it carries every environment profile.
    let listed = f.ok(&["definitions", "--store", &store]);
    let offered = list(&listed, "environment_profiles");
    assert_eq!(offered.len(), 385);
    assert!(
        offered.iter().all(|p| text(p, "designation") != "W12X40"),
        "the spent designation is no longer offered"
    );
    assert!(
        offered.iter().any(|p| text(p, "designation") == "W44X290"),
        "an unspent designation of the W and HP pack is offered"
    );
    assert!(
        offered.iter().any(|p| text(p, "designation") == "S24X106"),
        "an unspent designation of the S and C pack is offered"
    );
    assert!(
        offered.iter().any(|p| text(p, "designation") == "C15X40"),
        "an unspent C designation of the S and C pack is offered"
    );
    assert!(
        offered
            .iter()
            .any(|p| text(p, "designation") == "L203x203x28.6"),
        "an unspent L designation of the L pack is offered"
    );
    assert!(
        offered
            .iter()
            .any(|p| text(p, "designation") == "L203x102x25.4"),
        "another unspent L designation of the L pack is offered"
    );
    assert!(
        offered
            .iter()
            .any(|p| text(p, "designation") == "MC460x77.2"),
        "an unspent MC designation of the MC pack is offered"
    );

    // The model is self-contained: a fresh process reopens the store and reports the same
    // catalogue figures without the environment being named.
    let inspected = f.ok(&["inspect-elements", "--store", &store]);
    let members = at(&inspected, &["members"]).array().unwrap();
    assert_eq!(members.len(), 10);
    for member in members {
        let stored = at(member, &["stored_quantities"]);
        assert_eq!(text(at(stored, &["volume"]), "freshness"), "current");
        assert_eq!(text(at(stored, &["mass"]), "freshness"), "current");
    }
}
