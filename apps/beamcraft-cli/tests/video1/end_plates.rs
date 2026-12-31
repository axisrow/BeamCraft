// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! "Connections in one click" and "Edit a connection": the two end plates of the clip, each hung
//! on a library rafter at the slope that gives its length.

use super::{
    Demo, FASTENERS, MATERIALS, PROFILES, STEEL, line, list, mass_kg, number, scripted, strings,
    text,
};

use crate::support::script_lines;

use beamcraft_json::{Json, Limits};

use std::fs;

/// The clip prints a mass to 0.1 kg.
const SHOWN_KG: f64 = 0.05;
/// Half the depth of an HEA400 column: its flange face, where the plate stands.
const HALF_DEPTH: f64 = 195.0;
const COLUMN: &str = "019a7bf0-0000-7000-8000-000000962101";
const RAFTER: &str = "019a7bf0-0000-7000-8000-000000962102";
const PLATE: &str = "019a7bf0-0000-7000-8000-000000962103";
const WELD: &str = "019a7bf0-0000-7000-8000-000000962104";
const GROUP: &str = "019a7bf0-0000-7000-8000-000000962105";
const OWNER: &str = "019a7bf0-0000-7000-8000-000000962106";
const USER: &str = "019a7bf0-0000-7000-8000-000000962109";
/// The prefix of the operation ids of a joint; two digits follow.
const OPS: &str = "019a7bf0-0000-7000-8000-0000009621";

/// What the clip shows for one end plate.
struct Shown {
    /// The depth of the rafter's section, and the run and the rise of its axis from the eave at
    /// Z = 8000.
    depth: f64,
    end: [f64; 2],
    /// Width, length and thickness of the plate.
    size: [f64; 3],
    /// The extension up and down, beyond the flanges where the rafter is cut plumb.
    extension: f64,
    /// The bolt and its hole.
    bolt: &'static str,
    hole: f64,
    rows: usize,
    /// The distance of the first and the last row from the ends of the plate.
    edge: f64,
    gauge: f64,
    mass_kg: f64,
}

/// Pins the steel, the column section, one rafter section and the bolts a joint needs.
fn library(f: &Demo, section: &str, bolts: &[&str]) -> (String, String, String) {
    let steel = f.define("define-material", "--library", MATERIALS, STEEL);
    let hea = f.define("define-profile", "--library", PROFILES, "HEA400");
    let ipe = f.define("define-profile", "--library", PROFILES, section);
    for bolt in bolts {
        f.define("define-fastener", "--fastener-library", FASTENERS, bolt);
    }
    (steel, hea, ipe)
}

/// A personal workspace over a column and a rafter that is cut plumb where its plate stands.
struct Supports {
    workspace: String,
    base: String,
}

/// The column with its flange to +Y and the rafter cut at the plate. An unrolled column presents
/// its flange that way only, and a rolled member cannot be drilled.
fn supports(f: &Demo, steel: &str, hea: &str, ipe: &str, shown: &Shown) -> Supports {
    let store = f.store();
    let face = HALF_DEPTH + shown.size[2];
    script_lines(
        &f.shared.root,
        &store,
        &[
            scripted(&format!(
                "create-member --store {store} --new-id {COLUMN} --kind column --name COLUMN \
                 --start 0,0,0 --end 0,0,9000 --profile-digest {hea} --material-digest {steel}"
            )),
            scripted(&format!(
                "create-member --store {store} --new-id {RAFTER} --kind beam --name RAFTER \
                 --start 0,0,8000 --end 0,{},{} --profile-digest {ipe} --material-digest {steel}",
                shown.end[0],
                8000.0 + shown.end[1]
            )),
            scripted(&format!(
                "cut-by-plane --store {store} --id {RAFTER} --operation-id {OPS}07 \
                 --point 0,{face},0 --normal 0,1,0 --keep positive"
            )),
        ],
    );
    let workspace = f.shared.root.join("workspace").to_str().unwrap().to_owned();
    fs::create_dir(&workspace).unwrap();
    f.ok(
        "create-workspace",
        &["--workspace-dir", workspace.as_str(), "--user-id", USER],
    );
    let base = text(
        &f.ok_in(&workspace, "open-revision", &[]),
        "manifest_digest",
    );
    Supports { workspace, base }
}

/// The value of one result of a `calc` reply.
fn value<'a>(reply: &'a Json, name: &str) -> &'a Json {
    list(reply, "results")
        .iter()
        .find(|result| text(result, "name") == name)
        .map(|result| result.get("value").unwrap())
        .unwrap()
}

/// Hangs the plate on the plumb end of the rafter and binds the joint in one atomic script, the
/// way the ownership note of #960 prescribes.
fn hang(f: &Demo, supports: &Supports, steel: &str, shown: &Shown) {
    let face = HALF_DEPTH + shown.size[2];
    // The engine's own rule for a vertical plane through a member: the axis, the top and the
    // underside of the rafter where the plate stands.
    let station = f.ok(
        "calc",
        &[
            "--rule",
            "member-station",
            "--input",
            "p1=0,0,8000",
            "--input",
            &format!("p2=0,{},{}", shown.end[0], 8000.0 + shown.end[1]),
            "--input",
            &format!("h={}", shown.depth),
            "--input",
            &format!("station=0,{face},0"),
        ],
    );
    let depth = value(&station, "depth_mm").float().unwrap();
    let underside = value(&station, "underside").array().unwrap()[2]
        .float()
        .unwrap();
    // The length the clip shows is the depth of the rafter at the plumb cut plus the two
    // extensions: 450 / cos 6.0 deg + 50 is 502.48, and 400 / cos 11.3 deg + 30 is 437.92.
    assert!(
        (depth + 2.0 * shown.extension - shown.size[1]).abs() < 0.05,
        "{depth} deep at the cut"
    );
    let bottom = underside - shown.extension;
    let [width, length, thickness] = shown.size;
    let plane = format!("{},{face},{bottom},1,0,0,0,0,1", -width / 2.0);
    let (from, to) = (
        format!("0,{face},{bottom}"),
        format!("0,{face},{}", bottom + length),
    );
    let nominal: f64 = shown.bolt[1..].parse().unwrap();
    let script = Json::Array(vec![
        line(
            &supports.workspace,
            &format!(
                "create-plate --name PLT --material-digest {steel} --new-id {PLATE} \
                 --width {width} --length {length} --thickness {thickness} --plane {plane} \
                 --op-id {OPS}11"
            ),
        ),
        line(
            &supports.workspace,
            &format!(
                "create-weld --name W1 --new-id {WELD} --main {RAFTER} --secondary {PLATE} \
                 --location workshop --assemble auto --side arrow --type fillet --size 5 \
                 --path contact --all-around true --op-id {OPS}12"
            ),
        ),
        line(
            &supports.workspace,
            &format!(
                "create-bolt-group --name BG1 --new-id {GROUP} --parts {COLUMN},{PLATE} \
                 --designation {bolt} --hole-clearance {clearance} --point1 {from} --point2 {to} \
                 --plane-normal 0,1,0 --offset-start {edge} --count {rows} --offset-end {edge} \
                 --row-spacings {gauge} --cut-depth 80 --op-id {OPS}13",
                bolt = shown.bolt,
                clearance = shown.hole - nominal,
                edge = shown.edge,
                rows = shown.rows,
                gauge = shown.gauge,
            ),
        ),
        line(
            &supports.workspace,
            &format!(
                "record-create --name EP --kind end_plate_v1 \
                 --scope {COLUMN},{RAFTER},{PLATE},{WELD},{GROUP} --new-id {OWNER} \
                 --op-id {OPS}14"
            ),
        ),
    ]);
    let path = f.shared.root.join("joint.json");
    fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    let committed = f.ok_in(
        &supports.workspace,
        "run-script",
        &[
            "--file",
            path.to_str().unwrap(),
            "--atomic-base",
            &supports.base,
        ],
    );
    assert_eq!(
        text(&committed, "outcome"),
        "batch_committed",
        "{committed:?}"
    );
}

/// The part of an `inspect-elements` reply that carries an element id.
fn part<'a>(inspected: &'a Json, key: &str, id: &str) -> &'a Json {
    list(inspected, key)
        .iter()
        .find(|part| text(part, "element_id") == id)
        .unwrap()
}

/// The plate and its drilling as the panel and the sheet of the clip show them, and the records
/// that make the plate one component. `check` is the answer `check-model` gives this joint.
fn drilled(f: &Demo, store: &str, shown: &Shown, check: &str) {
    let inspected = f.ok_in(store, "inspect-elements", &[]);
    let (column, rafter, plate) = (
        part(&inspected, "members", COLUMN),
        part(&inspected, "members", RAFTER),
        part(&inspected, "plates", PLATE),
    );
    let dims = plate.get("dimensions_mm").unwrap();
    for (key, shown_mm) in [
        ("width", shown.size[0]),
        ("length", shown.size[1]),
        ("thickness", shown.size[2]),
    ] {
        assert_eq!(dims.get(key).unwrap().float().unwrap(), shown_mm, "{key}");
    }
    let mass = mass_kg(plate);
    assert!(
        (mass - shown.mass_kg).abs() < SHOWN_KG,
        "{mass} kg against {}",
        shown.mass_kg
    );
    // The sheet: the two hole columns sit the gauge apart, about the middle of the plate; the
    // rows share the length between the two edge distances.
    let holes = list(plate, "holes_mm");
    assert_eq!(holes.len(), 2 * shown.rows);
    let radius = shown.hole / 2.0;
    let columns = [
        shown.size[0] / 2.0 - shown.gauge / 2.0,
        shown.size[0] / 2.0 + shown.gauge / 2.0,
    ];
    let stations: Vec<f64> = (0..shown.rows)
        .map(|k| {
            shown.edge + (shown.size[1] - 2.0 * shown.edge) * k as f64 / (shown.rows - 1) as f64
        })
        .collect();
    let mut centres = Vec::new();
    for hole in holes {
        let points: Vec<Vec<f64>> = hole
            .array()
            .unwrap()
            .iter()
            .map(|point| {
                point
                    .array()
                    .unwrap()
                    .iter()
                    .map(|value| value.float().unwrap())
                    .collect()
            })
            .collect();
        let centre = [
            points.iter().map(|point| point[0]).sum::<f64>() / points.len() as f64,
            points.iter().map(|point| point[1]).sum::<f64>() / points.len() as f64,
        ];
        assert!(
            points
                .iter()
                .all(
                    |point| ((point[0] - centre[0]).hypot(point[1] - centre[1]) - radius).abs()
                        < 1e-6
                ),
            "{points:?}"
        );
        centres.push(centre);
    }
    for u in columns {
        for v in &stations {
            let here = centres
                .iter()
                .filter(|centre| (centre[0] - u).abs() < 1e-6 && (centre[1] - v).abs() < 1e-6)
                .count();
            assert_eq!(here, 1, "one hole at {u}, {v}: {centres:?}");
        }
    }
    // The bolts go through the plate and the flange of the column, never through the rafter.
    for host in [column, plate] {
        let records = list(host, "hole_records");
        assert_eq!(records.len(), 2 * shown.rows);
        assert!(
            records
                .iter()
                .all(|hole| text(hole, "generated_by") == GROUP),
            "{records:?}"
        );
    }
    assert!(list(rafter, "hole_records").is_empty());
    // The component: one record over the five parts, one workshop assembly behind the rafter,
    // one contact weld.
    let listed = f.ok_in(store, "record-list", &[]);
    let records = list(&listed, "records");
    assert_eq!(records.len(), 1);
    for (key, id) in [
        ("kind", "end_plate_v1"),
        ("id", OWNER),
        ("column", COLUMN),
        ("beam", RAFTER),
        ("plate", PLATE),
        ("weld", WELD),
        ("bolt_group", GROUP),
    ] {
        assert_eq!(text(&records[0], key), id);
    }
    let joined = f.ok_in(store, "assemblies", &[]);
    let assemblies = list(&joined, "assemblies");
    assert_eq!(assemblies.len(), 1);
    assert_eq!(text(&assemblies[0], "main"), RAFTER);
    assert_eq!(strings(&assemblies[0], "parts"), [RAFTER, PLATE]);
    let welded = f.ok_in(store, "welds", &[]);
    let welds = list(&welded, "welds");
    assert_eq!(welds.len(), 1);
    assert_eq!(text(&welds[0], "main"), RAFTER);
    assert_eq!(text(&welds[0], "secondary"), PLATE);
    assert_eq!(text(&welds[0], "path_source"), "contact");
    // The model check is a pinned answer, not a pass. With six holes per host it is green; with
    // eight and with ten the contact of the column and the plate stays undecided (#961). No rule
    // may fail.
    let checked = f.ok_in(store, "check-model", &[]);
    assert_eq!(text(&checked, "status"), check, "{checked:?}");
    assert!(
        list(&checked, "findings")
            .iter()
            .all(|finding| text(finding, "status") != "fail"),
        "{checked:?}"
    );
}

fn head(f: &Demo, store: &str) -> String {
    text(&f.ok_in(store, "open-revision", &[]), "revision_id")
}

#[test]
fn the_plate_at_the_start_of_beam_24_hangs_from_the_rafter_and_refuses_a_resize() {
    let f = Demo::new();
    let (steel, hea, ipe) = library(&f, "IPE450", &["M20"]);
    // Frames 1980 (33.0 s) and 2700 to 2862 (45.0 to 47.7 s): beam 5 is an IPE450 rising 1261.25
    // over 12000 from Z 8000. Its end plate is PL20*210, 502.5 long, 25 beyond the flanges up and
    // down, M20 in a 22 hole, 55 from each end, gauge 110, 4 rows, 8 holes, 16.1 kg. Frame 2820
    // (47.0 s), its sheet: 50, 110, 50 across and 55, 130.8, 130.8, 130.8, 55 along.
    let shown = Shown {
        depth: 450.0,
        end: [12000.0, 1261.25],
        size: [210.0, 502.5, 20.0],
        extension: 25.0,
        bolt: "M20",
        hole: 22.0,
        rows: 4,
        edge: 55.0,
        gauge: 110.0,
        mass_kg: 16.1,
    };
    let frame = supports(&f, &steel, &hea, &ipe, &shown);
    hang(&f, &frame, &steel, &shown);
    drilled(&f, &frame.workspace, &shown, "unknown");
    // The same panel lists the rafter as 11877.1 mm long. Between the two points it gives the
    // rafter measures 12066.10: PARTIAL, the clip takes 189 mm off for joints it does not show,
    // and nothing here derives that.
    let rafter = f
        .members(&frame.workspace)
        .into_iter()
        .find(|member| text(member, "element_id") == RAFTER)
        .unwrap();
    assert!((number(&rafter, "axis_length_mm") - 12066.099).abs() < 0.001);
    // Frames 3300 to 3405 (55.0 to 56.75 s): extension up/down 25 to 90 and extension sides 10
    // to 28 turn the plate into PL20*246, 632.5 long, 23.7 kg. BeamCraft takes no resize of a
    // driven plate: the edit is refused and writes nothing (#965).
    let before = head(&f, &frame.workspace);
    assert_eq!(
        f.refused_in(
            &frame.workspace,
            "move-plate-edge",
            &[
                "--id",
                PLATE,
                "--edge",
                "0",
                "--delta",
                "0,-65",
                "--op-id",
                &format!("{OPS}21")
            ]
        ),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(head(&f, &frame.workspace), before);
}

#[test]
fn the_plate_at_the_start_of_beam_6_keeps_its_first_bolt_and_is_rebuilt_for_the_second() {
    // Frame 1320 (22.0 s): end plate 65 is PL15*180, 437.9 long, 15 beyond the flanges, M20 in a
    // 22 hole, 50 from each end, 3 rows, 6 holes, 9.0 kg. Its rafter is an IPE400 whose end
    // points the clip never shows: the fixture takes the slope that makes the length, 11.3
    // degrees, and spaces the rows as on the drawn plate of the clip.
    let cosine: f64 = 400.0 / 407.9;
    let end = [6000.0, 6000.0 * (1.0 / (cosine * cosine) - 1.0).sqrt()];
    let first = Shown {
        depth: 400.0,
        end,
        size: [180.0, 437.9, 15.0],
        extension: 15.0,
        bolt: "M20",
        hole: 22.0,
        rows: 3,
        edge: 50.0,
        gauge: 110.0,
        mass_kg: 9.0,
    };
    let f = Demo::new();
    let (steel, hea, ipe) = library(&f, "IPE400", &["M20", "M27"]);
    let frame = supports(&f, &steel, &hea, &ipe, &first);
    hang(&f, &frame, &steel, &first);
    drilled(&f, &frame.workspace, &first, "green");
    // Frames 1440 to 1620 (24.0 to 27.0 s): bolt 27 in a 29 hole and 5 rows are edited into the
    // same connection. Through its owner BeamCraft takes the station spacing and one gauge only:
    // the edit is refused and writes nothing, so the second state is a joint of its own.
    let before = head(&f, &frame.workspace);
    assert_eq!(
        f.refused_in(
            &frame.workspace,
            "update-bolt-group",
            &[
                "--target",
                OWNER,
                "--repin",
                "true",
                "--designation",
                "M27",
                "--fastener-library",
                FASTENERS,
                "--op-id",
                &format!("{OPS}22")
            ]
        ),
        "INVALID_ARGUMENT"
    );
    assert_eq!(head(&f, &frame.workspace), before);
    // Frames 1500 and 1620 (25.0 and 27.0 s): PL15*180, 437.9 long, M27 in a 29 hole, 5 rows,
    // 10 holes, 8.5 kg. The European library gives M27 a 30 hole; the clip's 29 is the
    // clearance of 2 the group takes at its creation.
    let last = Shown {
        bolt: "M27",
        hole: 29.0,
        rows: 5,
        mass_kg: 8.5,
        ..first
    };
    let g = Demo::new();
    let (steel, hea, ipe) = library(&g, "IPE400", &["M27"]);
    let frame = supports(&g, &steel, &hea, &ipe, &last);
    hang(&g, &frame, &steel, &last);
    drilled(&g, &frame.workspace, &last, "unknown");
}
