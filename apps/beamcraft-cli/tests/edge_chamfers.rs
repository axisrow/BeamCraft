// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
//! A13 chamfers along the edges of plates and members, through the CLI.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use crate::support;
use beamcraft_json::Json;
use support::StoreFixture;

const RECORD: &str = "019a7bf0-0000-7000-8000-000000ec0001";
const OTHER: &str = "019a7bf0-0000-7000-8000-000000ec0002";
const EDIT: &str = "019a7bf0-0000-7000-8000-000000ec0003";

fn ok(f: &StoreFixture, command: &str, args: &[&str]) -> Json {
    let (code, reply) = f.run(command, args);
    assert_eq!(code, 0, "{command} {args:?}: {reply:?}");
    reply
}
fn at<'a>(json: &'a Json, path: &[&str]) -> &'a Json {
    path.iter()
        .fold(json, |json, key| json.get(key).unwrap_or(&Json::Null))
}
fn text(json: &Json, path: &[&str]) -> String {
    at(json, path).string().unwrap().to_owned()
}
fn volume(reply: &Json) -> f64 {
    at(reply, &["element", "quantities", "volume", "mm3"])
        .float()
        .unwrap()
}
/// A 100 x 50 x 10 plate, 50000 mm3.
fn plate(f: &StoreFixture) -> String {
    let args = ["--width", "100", "--length", "50", "--thickness", "10"];
    text(&ok(f, "create-plate", &args), &["plate", "element_id"])
}
/// Chamfers the top edge along X at y = 0.
fn chamfer(f: &StoreFixture, id: &str, record: &str, more: &[&str]) -> (i32, Json) {
    let mut args = vec!["--id", id, "--operation-id", record];
    args.extend(["--from", "20,0,10", "--to", "80,0,10"]);
    args.extend(more);
    f.run("chamfer-edge", &args)
}
fn removed(f: &StoreFixture, id: &str, more: &[&str]) -> f64 {
    let (code, reply) = chamfer(f, id, RECORD, more);
    assert_eq!(code, 0, "{more:?}: {reply:?}");
    50_000.0 - volume(&reply)
}
fn near(found: f64, expected: f64, within: f64) {
    assert!((found - expected).abs() < within, "{found} of {expected}");
}

#[test]
fn each_shape_and_end_takes_its_own_volume() {
    let quarter = std::f64::consts::FRAC_PI_4;
    let square = ["--from-end", "straight", "--to-end", "straight"];
    let cases: [(&[&str], f64); 9] = [
        // A full chamfer runs over the whole edge, whatever points are given.
        (&["--distance-x", "4"], 8.0 * 100.0),
        (&["--distance-x", "4", "--distance-y", "6"], 12.0 * 100.0),
        (&["--distance-x", "4", "--shape", "square"], 16.0 * 100.0),
        (
            &["--distance-x", "4", "--shape", "round"],
            16.0 * (1.0 - quarter) * 100.0,
        ),
        (
            &["--distance-x", "4", "--shape", "hollow"],
            16.0 * quarter * 100.0,
        ),
        (
            &[
                "--distance-x",
                "4",
                square[0],
                square[1],
                square[2],
                square[3],
            ],
            8.0 * 60.0,
        ),
        // Over a run-out the cut is a pyramid, a third of the prism.
        (
            &[
                "--distance-x",
                "4",
                "--from-end",
                "bevelled",
                "--from-end-length",
                "12",
                "--to-end",
                "straight",
            ],
            8.0 * (48.0 + 4.0),
        ),
        (
            &[
                "--distance-x",
                "4",
                "--from-end",
                "bevelled",
                "--from-end-length",
                "12",
                "--to-end",
                "bevelled",
                "--to-end-length",
                "6",
            ],
            8.0 * (42.0 + 4.0 + 2.0),
        ),
        // Right through the plate: a bevel of the whole edge.
        (&["--distance-x", "5", "--distance-y", "10"], 25.0 * 100.0),
    ];
    for (args, expected) in cases {
        let f = StoreFixture::new("chamfer-shapes");
        let id = plate(&f);
        let within = if args.iter().any(|a| matches!(*a, "round" | "hollow")) {
            20.0
        } else {
            0.01
        };
        near(removed(&f, &id, args), expected, within);
        ok(&f, "open-revision", &[]);
    }
}

#[test]
fn the_first_distance_lies_on_the_chosen_face() {
    let first_leg = |face: &[&str]| -> Vec<f64> {
        let f = StoreFixture::new("chamfer-face");
        let id = plate(&f);
        let mut args = vec!["--distance-x", "3", "--distance-y", "7"];
        args.extend(face);
        let (code, reply) = chamfer(&f, &id, RECORD, &args);
        assert_eq!(code, 0, "{reply:?}");
        let cut = &at(&reply, &["element", "cuts"]).array().unwrap()[0];
        let leg = at(cut, &["normal"]).array().unwrap();
        leg.iter().map(|v| v.float().unwrap()).collect()
    };
    // On top of the plate the distance goes in along Y, on its side down along Z.
    assert_eq!(first_leg(&[]), [0.0, 1.0, 0.0]);
    assert_eq!(first_leg(&["--face", "0,-1,0"]), [0.0, 0.0, -1.0]);
}

#[test]
fn a_chamfer_is_edited_replayed_and_removed() {
    let f = StoreFixture::new("chamfer-edit");
    let id = plate(&f);
    near(
        removed(&f, &id, &["--distance-x", "4", "--op-id", OTHER]),
        800.0,
        0.01,
    );
    let again = chamfer(&f, &id, RECORD, &["--distance-x", "4", "--op-id", OTHER]);
    assert_eq!(text(&again.1, &["outcome"]), "chamfer_replayed");
    let edit = |distance: &str| {
        let args = [
            "--id",
            &id,
            "--operation-id",
            RECORD,
            "--from",
            "0,0,10",
            "--to",
            "100,0,10",
            "--distance-x",
            distance,
            "--op-id",
            EDIT,
        ];
        f.run("update-chamfer", &args)
    };
    let (code, reply) = edit("6");
    assert_eq!(code, 0, "{reply:?}");
    near(50_000.0 - volume(&reply), 1800.0, 0.01);
    assert_eq!(text(&edit("6").1, &["outcome"]), "chamfer_replayed");
    assert_ne!(edit("7").0, 0);
    // A plane cut and a chamfer do not take each other's edit.
    let plane = [
        "--point", "80,0,0", "--normal", "1,0,0", "--keep", "negative",
    ];
    let mut args = vec!["--id", &id, "--operation-id", RECORD];
    args.extend(plane);
    assert_ne!(f.run("update-cut", &args).0, 0);
    let args = ["--id", &id, "--operation-id", RECORD];
    let reply = ok(&f, "remove-cut", &args);
    near(volume(&reply), 50_000.0, 0.01);
    ok(&f, "open-revision", &[]);
}

#[test]
fn what_is_no_outer_edge_is_refused() {
    let f = StoreFixture::new("chamfer-refusals");
    let id = plate(&f);
    let head = ok(&f, "inspect-elements", &[]);
    let run = |from: &str, to: &str, more: &[&str]| {
        let mut args = vec![
            "--id",
            &id,
            "--operation-id",
            RECORD,
            "--from",
            from,
            "--to",
            to,
        ];
        args.extend(more);
        let (code, reply) = f.run("chamfer-edge", &args);
        assert_ne!(code, 0, "{from} {to} {more:?}: {reply:?}");
    };
    let size = ["--distance-x", "4"];
    run("20,20,10", "60,20,10", &size); // in the middle of a face
    run("0,0,10", "100,50,10", &size); // two different edges
    run(
        "20,0,10",
        "20,0,10",
        &[
            "--distance-x",
            "4",
            "--from-end",
            "straight",
            "--to-end",
            "straight",
        ],
    );
    run("20,0,10", "60,0,10", &["--distance-x", "0"]);
    run(
        "20,0,10",
        "60,0,10",
        &["--distance-x", "200", "--distance-y", "200"],
    );
    run("20,0,10", "60,0,10", &["--distance-x", "nan"]);
    run(
        "20,0,10",
        "60,0,10",
        &["--distance-x", "4", "--shape", "groove"],
    );
    run(
        "20,0,10",
        "60,0,10",
        &["--distance-x", "4", "--from-end", "bevelled"],
    );
    run(
        "20,0,10",
        "60,0,10",
        &[
            "--distance-x",
            "4",
            "--from-end",
            "bevelled",
            "--from-end-length",
            "30",
            "--to-end",
            "bevelled",
            "--to-end-length",
            "30",
        ],
    );
    assert_eq!(ok(&f, "inspect-elements", &[]), head);
}

#[test]
fn chamfers_cross_at_a_corner_and_go_with_a_copy() {
    let f = StoreFixture::new("chamfer-copies");
    let id = plate(&f);
    near(removed(&f, &id, &["--distance-x", "4"]), 800.0, 0.01);
    let args = [
        "--id",
        &id,
        "--operation-id",
        OTHER,
        "--from",
        "0,10,10",
        "--to",
        "0,40,10",
        "--distance-x",
        "4",
    ];
    let reply = ok(&f, "chamfer-edge", &args);
    // Two edges less the wedge they share at the corner.
    near(50_000.0 - volume(&reply), 800.0 + 400.0 - 64.0 / 3.0, 0.01);
    ok(&f, "copy-element", &["--id", &id, "--offset", "0,200,0"]);
    let head = ok(&f, "inspect-elements", &[]);
    let volumes: Vec<f64> = at(&head, &["plates"])
        .array()
        .unwrap()
        .iter()
        .map(|p| at(p, &["quantities", "volume", "mm3"]).float().unwrap())
        .collect();
    assert_eq!(volumes.len(), 2);
    near(volumes[0], volumes[1], 1e-6);
    ok(&f, "open-revision", &[]);
}

#[test]
fn a_slanting_edge_takes_every_shape_with_every_end() {
    let quarter = std::f64::consts::FRAC_PI_4;
    let areas = [
        ("straight", 12.0),
        ("square", 24.0),
        ("round", 24.0 * (1.0 - quarter)),
        ("hollow", 24.0 * quarter),
    ];
    for (shape, area) in areas {
        for end in ["straight", "bevelled"] {
            let f = StoreFixture::new("chamfer-slanting");
            let contour = "0,0;137.3,41.7;101.9,133.1;7.7,95.3";
            let args = ["--contour", contour, "--thickness", "12"];
            let made = ok(&f, "create-plate", &args);
            let id = text(&made, &["plate", "element_id"]);
            let before = at(&made, &["plate", "quantities", "volume", "mm3"]).float();
            let points = ["--from", "27.46,8.34,12", "--to", "109.84,33.36,12"];
            let mut args = vec!["--id", &id, "--operation-id", RECORD, "--shape", shape];
            args.extend(points);
            args.extend(["--distance-x", "4", "--distance-y", "6"]);
            args.extend(["--from-end", end, "--to-end", end]);
            if end == "bevelled" {
                args.extend(["--from-end-length", "9", "--to-end-length", "15"]);
            }
            let reply = ok(&f, "chamfer-edge", &args);
            let taken = before.unwrap() - volume(&reply);
            let length = 82.38_f64.hypot(25.02);
            if end == "straight" {
                near(taken, area * length, 0.02 * area * length);
            } else {
                assert!(taken > 0.8 * area * (length - 24.0) && taken < area * length);
            }
            ok(&f, "open-revision", &[]);
        }
    }
}

/// A beam along world X on the section of `profile`.
fn beam(f: &StoreFixture, profile: &[&str], end: &str) -> (String, f64) {
    let digest = text(&ok(f, "define-profile", profile), &["definition", "digest"]);
    let args = [
        "--kind",
        "beam",
        "--start",
        "0,0,0",
        "--end",
        end,
        "--profile-digest",
        &digest,
    ];
    let made = ok(f, "create-member", &args);
    let volume = at(&made, &["member", "quantities", "volume", "mm3"]);
    (
        text(&made, &["member", "element_id"]),
        volume.float().unwrap(),
    )
}

#[test]
fn edges_of_sections_are_chamfered() {
    let f = StoreFixture::new("chamfer-sections");
    // The end of the top flange of an I section, a bevel for a flange weld: 45 degrees through
    // the 10 mm flange.
    let profile = [
        "--family", "i_shape", "--h", "200", "--b", "100", "--tw", "6", "--tf", "10", "--r", "0",
    ];
    let (id, before) = beam(&f, &profile, "1000,0,0");
    let args = [
        "--id",
        &id,
        "--operation-id",
        RECORD,
        "--from",
        "0,-30,100",
        "--to",
        "0,30,100",
        "--distance-x",
        "10",
    ];
    let reply = ok(&f, "chamfer-edge", &args);
    near(before - volume(&reply), 50.0 * 100.0, 0.5);
    // The long edge of the same flange.
    let args = [
        "--id",
        &id,
        "--operation-id",
        OTHER,
        "--from",
        "300,50,100",
        "--to",
        "700,50,100",
        "--distance-x",
        "4",
        "--from-end",
        "straight",
        "--to-end",
        "straight",
    ];
    let next = ok(&f, "chamfer-edge", &args);
    near(volume(&reply) - volume(&next), 8.0 * 400.0, 0.5);
    ok(&f, "open-revision", &[]);
}

#[test]
fn a_split_member_keeps_a_chamfer_on_both_halves() {
    let f = StoreFixture::new("chamfer-split");
    let profile = [
        "--family", "rhs", "--h", "100", "--b", "100", "--t", "8", "--r", "0",
    ];
    let (id, before) = beam(&f, &profile, "1000,0,0");
    let args = [
        "--id",
        &id,
        "--operation-id",
        RECORD,
        "--from",
        "100,50,50",
        "--to",
        "900,50,50",
        "--distance-x",
        "4",
    ];
    let whole = volume(&ok(&f, "chamfer-edge", &args));
    near(before - whole, 8.0 * 1000.0, 0.5);
    let args = [
        "--id",
        &id,
        "--operation-id",
        OTHER,
        "--new-id",
        EDIT,
        "--new-name",
        "Half",
        "--point",
        "400,0,0",
        "--normal",
        "1,0,0",
        "--keep",
        "negative",
    ];
    ok(&f, "split-part", &args);
    let head = ok(&f, "inspect-elements", &[]);
    let total: f64 = at(&head, &["members"])
        .array()
        .unwrap()
        .iter()
        .map(|m| at(m, &["quantities", "volume", "mm3"]).float().unwrap())
        .sum();
    near(total, whole, 0.5);
}

#[test]
fn a_chamfered_plate_keeps_its_points_to_snap_to() {
    let f = StoreFixture::new("edge-chamfer-snap");
    let id = plate(&f);
    let (code, reply) = chamfer(&f, &id, RECORD, &["--distance-x", "4"]);
    assert_eq!(code, 0, "{reply:?}");
    let distance = |point: &str, kinds: &str| {
        let args = ["--point", point, "--radius", "1", "--kinds", kinds];
        let reply = ok(&f, "snap", &args);
        let first = at(&reply, &["candidates"])
            .array()
            .unwrap()
            .first()
            .cloned();
        first.map(|hit| at(&hit, &["distance_mm"]).float().unwrap())
    };
    // The corners the chamfer left alone, the ones it made, and a point along its new edge.
    for corner in ["100,50,10", "100,50,0", "100,0,0", "100,4,10", "0,0,6"] {
        assert_eq!(distance(corner, "vertex"), Some(0.0), "{corner}");
    }
    assert_eq!(distance("100,0,10", "vertex"), None);
    assert_eq!(distance("30,4,10", "edge"), Some(0.0));
}
