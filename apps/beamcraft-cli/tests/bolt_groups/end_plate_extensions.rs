// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Issue 965 through the real `beamcraft` binary: the extensions of a bound end plate change
//! through its owner, one undo unit per edit, and the owner, the plate, the weld, the group and
//! the beam keep their identities. The joint is original and synthetic: an I-section beam, a
//! plate 175 x 540 x 20 and M20 bolts in five stations at 70 with 130 to the plate's edges. The
//! beam is 360 deep with 90 beyond it on both sides, or 457.2 deep with 41.4: a depth and
//! extensions that f32 cannot hold exactly, which is what the operation is measured against.
//! The pitch and the offsets are fixture values; no rule of a design product is reproduced and
//! no parity is claimed.

use super::{Fixture, Json, owned, strings, strs};
use crate::support::{at, list, text};
use std::fs;

const COLUMN: &str = "019a7bf0-0000-7000-8000-000000965101";
const BEAM: &str = "019a7bf0-0000-7000-8000-000000965102";
const PLATE: &str = "019a7bf0-0000-7000-8000-000000965103";
const WELD: &str = "019a7bf0-0000-7000-8000-000000965104";
const ROWS: &str = "019a7bf0-0000-7000-8000-000000965105";
const OWNER: &str = "019a7bf0-0000-7000-8000-000000965006";
const ABSENT: &str = "019a7bf0-0000-7000-8000-000000965099";
const PLATE_OP: &str = "019a7bf0-0000-7000-8000-000000965007";
const WELD_OP: &str = "019a7bf0-0000-7000-8000-000000965008";
const BIND_OP: &str = "019a7bf0-0000-7000-8000-000000965010";
const DRILL: &str = "019a7bf0-0000-7000-8000-000000965113";
const EDIT: &str = "019a7bf0-0000-7000-8000-000000965114";
const EDIT2: &str = "019a7bf0-0000-7000-8000-000000965119";
const EDGE: &str = "019a7bf0-0000-7000-8000-000000965115";
const ONE_SIDE: &str = "019a7bf0-0000-7000-8000-000000965116";
const APPROVE: &str = "019a7bf0-0000-7000-8000-000000965117";
const FROZEN: &str = "019a7bf0-0000-7000-8000-000000965118";

/// The frame of the joint in a personal workspace: the material, the European M20, a column
/// and a beam `depth` deep whose axis is 500 up.
fn frame(depth: &str) -> Fixture {
    let mut f = Fixture::new();
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../environments/europe/din-fasteners.usda"
    );
    f.ok(&owned(
        "define-material",
        &["--name", "FixtureSteel", "--density", "7850"],
    ));
    f.ok(&owned(
        "define-fastener",
        &["--fastener-library", library, "--designation", "M20"],
    ));
    for (id, kind, start, end, h, b, tw, tf) in [
        (
            COLUMN, "column", "0,0,0", "0,0,1000", "300", "320", "12", "15",
        ),
        (
            BEAM,
            "beam",
            "0,170,500",
            "0,1000,500",
            depth,
            "170",
            "8",
            "12.7",
        ),
    ] {
        let profile = f.ok(&owned(
            "define-profile",
            &[
                "--family", "i_shape", "--h", h, "--b", b, "--tw", tw, "--tf", tf, "--r", "0",
            ],
        ));
        let digest = text(at(&profile, &["definition"]), "digest");
        f.ok(&owned(
            "create-member",
            &[
                "--new-id",
                id,
                "--kind",
                kind,
                "--start",
                start,
                "--end",
                end,
                "--material",
                "FixtureSteel",
                "--profile-digest",
                &digest,
            ],
        ));
    }
    f.fork();
    f
}

/// The plate, the workshop weld, the drilling group and the owner record, in one atomic draft.
/// The plate spans 230 to 770 whatever the beam's depth: 90 beyond a beam 360 deep, 41.4 beyond
/// one 457.2 deep.
fn joint(f: &Fixture, base: &str) -> Vec<String> {
    joint_with(f, base, false, false)
}

fn joint_with(f: &Fixture, base: &str, single: bool, update_in_draft: bool) -> Vec<String> {
    let store = f.workspace.as_deref().unwrap();
    let line = |tokens: &[&str]| {
        Json::Array(
            tokens
                .iter()
                .copied()
                .chain(["--store", store])
                .map(Json::text)
                .collect(),
        )
    };
    let parts = format!("{COLUMN},{PLATE}");
    let mut group = vec![
        "create-bolt-group",
        "--name",
        "BG9",
        "--new-id",
        ROWS,
        "--parts",
        &parts,
        "--designation",
        "M20",
        "--point1",
        "0,170,230",
        "--point2",
        "0,170,770",
        "--plane-normal",
        "0,1,0",
        "--offset-start",
        "130",
    ];
    if single {
        group.extend(["--spacings", "none"]);
    } else {
        group.extend(["--count", "5", "--offset-end", "130"]);
    }
    group.extend([
        "--row-spacings",
        "90",
        "--cut-depth",
        "80",
        "--op-id",
        DRILL,
    ]);
    let mut lines = vec![
        line(&[
            "create-plate",
            "--name",
            "PLT9",
            "--material",
            "FixtureSteel",
            "--new-id",
            PLATE,
            "--width",
            "175",
            "--length",
            "540",
            "--thickness",
            "20",
            "--plane",
            "-87.5,170,230,1,0,0,0,0,1",
            "--op-id",
            PLATE_OP,
        ]),
        line(&[
            "create-weld",
            "--name",
            "W9",
            "--new-id",
            WELD,
            "--main",
            BEAM,
            "--secondary",
            PLATE,
            "--location",
            "workshop",
            "--assemble",
            "auto",
            "--side",
            "arrow",
            "--type",
            "fillet",
            "--size",
            "5",
            "--path",
            "contact",
            "--all-around",
            "true",
            "--op-id",
            WELD_OP,
        ]),
        line(&group),
        line(&[
            "record-create",
            "--name",
            "EP9",
            "--kind",
            "end_plate_v1",
            "--scope",
            &format!("{COLUMN},{BEAM},{PLATE},{WELD},{ROWS}"),
            "--new-id",
            OWNER,
            "--op-id",
            BIND_OP,
        ]),
    ];
    if update_in_draft {
        lines.push(line(&[
            "update-bolt-group",
            "--target",
            OWNER,
            "--row-spacings",
            "100",
            "--op-id",
            EDIT,
        ]));
    }
    let script = Json::Array(lines);
    let path = f.shared.root.join("end-plate-extensions.json");
    fs::write(
        &path,
        script.encode(&beamcraft_json::Limits::DEFAULT).unwrap(),
    )
    .unwrap();
    owned(
        "run-script",
        &["--file", path.to_str().unwrap(), "--atomic-base", base],
    )
}

/// One typed edit: the owner and its two extensions.
fn edit(op: &str, above: &str, below: &str) -> Vec<String> {
    owned(
        "update-end-plate",
        &[
            "--target",
            OWNER,
            "--extension-above",
            above,
            "--extension-below",
            below,
            "--op-id",
            op,
        ],
    )
}

#[derive(Debug, PartialEq)]
struct State {
    members: Vec<Json>,
    plates: Vec<Json>,
    groups: Vec<Json>,
}

/// Each call reopens the committed store in independent processes.
fn read(f: &Fixture) -> State {
    let parts = f.ok(&strs("inspect-elements", &[]));
    State {
        members: list(&parts, "members").to_vec(),
        plates: list(&parts, "plates").to_vec(),
        groups: f.groups(),
    }
}

fn near(actual: &str, expected: f64) -> bool {
    actual
        .parse::<f64>()
        .is_ok_and(|value| (value - expected).abs() < 1e-6)
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-6
}

/// The plate's contour, the stations and the holes the edit wrote.
fn check(state: &State, length: f64, stations: usize, contour: [[f64; 2]; 4], ends: [[f64; 3]; 2]) {
    let plate = state
        .plates
        .iter()
        .find(|part| text(part, "element_id") == PLATE)
        .expect("the plate");
    assert_eq!(text(plate, "element_id"), PLATE);
    let dimensions = at(plate, &["dimensions_mm"]);
    assert!(close(
        dimensions.get("length").unwrap().float().unwrap(),
        length
    ));
    assert!(close(
        dimensions.get("width").unwrap().float().unwrap(),
        175.
    ));
    assert!(close(
        dimensions.get("thickness").unwrap().float().unwrap(),
        20.
    ));
    let points = list(plate, "contour_points_mm");
    assert_eq!(points.len(), 4);
    for (point, expected) in points.iter().zip(contour) {
        let values = point.array().unwrap();
        assert!(close(values[0].float().unwrap(), expected[0]));
        assert!(close(values[1].float().unwrap(), expected[1]));
    }
    for part in [&state.plates[0], &state.members[0]] {
        let holes = list(part, "hole_records");
        assert_eq!(holes.len(), 2 * stations);
        assert!(holes.iter().all(|hole| text(hole, "generated_by") == ROWS));
    }
    let group = state
        .groups
        .iter()
        .find(|group| text(group, "id") == ROWS)
        .expect("the group");
    assert_eq!(text(group, "id"), ROWS);
    assert_eq!(strings(group, "row_spacings_mm"), ["90"]);
    let spacings = strings(group, "spacings_mm");
    assert_eq!(spacings.len(), stations - 1);
    assert!(spacings.iter().all(|interval| near(interval, 70.)));
    for (key, expected) in [("point1_mm", ends[0]), ("point2_mm", ends[1])] {
        let values = strings(group, key);
        assert!(
            values.iter().zip(expected).all(|(value, n)| near(value, n)),
            "{key}"
        );
    }
}

#[test]
fn two_extension_edits_grow_the_plate_in_two_undo_units_and_reopen() {
    let f = frame("360");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let placed = f.ok(&joint(&f, &base));
    assert_eq!(text(&placed, "outcome"), "batch_committed");
    // Every read below reopens the store in a process of its own. Bound as it is, the plate
    // reaches 90 beyond the beam on both sides: 540 long, 5 rows, 10 holes.
    let first = read(&f);
    check(
        &first,
        540.,
        5,
        [[0., 0.], [175., 0.], [175., 540.], [0., 540.]],
        [[0., 170., 230.], [0., 170., 770.]],
    );
    let bindings = || list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    let saved = bindings();
    let workshop = |word: &str| list(&f.ok(&strs(word, &[])), word).to_vec();
    let assembly_before = workshop("assemblies");
    let weld_before = workshop("welds");

    // The preview answers what an edit of both extensions would write, and writes nothing.
    let head = f.head();
    let preview = f.ok(&owned(
        "preview-end-plate",
        &[
            "--target",
            OWNER,
            "--extension-above",
            "160",
            "--extension-below",
            "160",
        ],
    ));
    assert_eq!(text(&preview, "outcome"), "end_plate_extensions_solved");
    let solved = at(&preview, &["solved"]);
    assert!(near(&text(solved, "length_mm"), 680.));
    assert_eq!(text(solved, "stations"), "7");
    assert_eq!(text(solved, "pitch_mm"), "70");
    assert_eq!(text(solved, "plate_holes"), "14");
    assert_eq!(text(solved, "member_holes"), "14");
    assert_eq!(f.head(), head, "a preview writes nothing");

    // First edit: the top edge only. The bottom edge and the lower stations stay where they
    // are, and one row is added above. 540 to 610, 5 to 6 rows, 10 to 12 holes.
    let raised = f.ok(&edit(EDIT, "160", "90"));
    assert_eq!(text(&raised, "outcome"), "end_plate_extensions_committed");
    assert_eq!(text(&raised, "owner"), OWNER);
    let middle = read(&f);
    check(
        &middle,
        610.,
        6,
        [[0., 0.], [175., 0.], [175., 610.], [0., 610.]],
        [[0., 170., 230.], [0., 170., 840.]],
    );

    // Second edit: the bottom edge now, and the top edge stays. 610 to 680, 6 to 7 rows,
    // 12 to 14 holes.
    let extended = f.ok(&edit(EDIT2, "160", "160"));
    assert_eq!(text(&extended, "outcome"), "end_plate_extensions_committed");
    let last = read(&f);
    check(
        &last,
        680.,
        7,
        [[0., -70.], [175., -70.], [175., 610.], [0., 610.]],
        [[0., 170., 160.], [0., 170., 840.]],
    );
    assert_eq!(bindings(), saved, "the owner and its roles are stable");
    assert_eq!(last.members[1], first.members[1], "the beam is untouched");

    // Each edit is one operation: a verbatim retry of the second replays, and the same id with
    // other values is reuse. Every refusal of `rejected` leaves the head where it was.
    let head = f.head();
    let retry = f.ok(&edit(EDIT2, "160", "160"));
    assert_eq!(text(&retry, "outcome"), "end_plate_extensions_replayed");
    assert_eq!(f.head(), head);
    assert_eq!(f.rejected(&edit(EDIT2, "230", "230")), "OP_ID_REUSE");

    // Two undo units, each returned as a reopened store reads it, and redo walks them again.
    f.undo();
    assert_eq!(read(&f), middle);
    f.undo();
    assert_eq!(read(&f), first);
    f.redo();
    assert_eq!(read(&f), middle);
    f.redo();
    assert_eq!(read(&f), last);

    // The joint still has its one assembly and its one workshop weld, read back the same as
    // before the edits: the contact line is the outline of the beam's end, which neither edit
    // moves. The weld is solved again and comes out the same, so the guard sees neither of its
    // keys.
    assert_eq!(workshop("assemblies"), assembly_before);
    let welds = workshop("welds");
    assert_eq!(welds, weld_before);
    assert_eq!(welds.len(), 1);
    assert_eq!(text(&welds[0], "id"), WELD);
    assert_eq!(text(&welds[0], "main"), BEAM);
    assert_eq!(text(&welds[0], "secondary"), PLATE);
    assert_eq!(text(&welds[0], "path_source"), "contact");
}

#[test]
fn a_length_that_invents_a_row_is_refused_without_a_write() {
    // The beam is 457.2 deep: f32 holds 228.6 as 228.60000610351562. A reach read off the f32
    // mesh is 1.2e-5 mm off, and a whole pitch of growth then no longer fits a 1e-6 tolerance.
    // The reach is read off the body's own vertices, so the one-sided edit below commits.
    let f = frame("457.2");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&joint(&f, &base));
    // Each `rejected` compares the head before and after its command.
    for (code, target, above, below) in [
        // 570 long: 310 between the offsets is not a multiple of 70.
        ("INVALID_ARGUMENT", OWNER, "71.4", "41.4"),
        ("INVALID_ARGUMENT", OWNER, "0", "41.4"),
        ("INVALID_ARGUMENT", OWNER, "-1", "41.4"),
        ("INVALID_ARGUMENT", OWNER, "41.4", "41.4"),
        ("NOT_FOUND", ROWS, "111.4", "111.4"),
        ("NOT_FOUND", ABSENT, "111.4", "111.4"),
    ] {
        let refused = f.rejected(&owned(
            "update-end-plate",
            &[
                "--target",
                target,
                "--extension-above",
                above,
                "--extension-below",
                below,
                "--op-id",
                EDIT,
            ],
        ));
        assert_eq!(refused, code, "{target} {above} {below}");
    }
    // The plain-plate and group paths are still refused on a bound plate.
    assert_eq!(
        f.rejected(&owned(
            "move-plate-edge",
            &[
                "--id", PLATE, "--edge", "0", "--delta", "0,-70", "--op-id", EDGE
            ],
        )),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(
        f.rejected(&owned(
            "update-bolt-group",
            &[
                "--target",
                ROWS,
                "--count",
                "6",
                "--offset-end",
                "130",
                "--row-spacings",
                "90",
            ],
        )),
        "DEPENDENCY_CONFLICT"
    );

    // Only the top edge moves: 610 takes one more station above, the lower ones stay. On the
    // f32 reach this is the edit that was refused as an invented row.
    let raised = f.ok(&edit(ONE_SIDE, "111.4", "41.4"));
    assert_eq!(text(&raised, "outcome"), "end_plate_extensions_committed");
    let higher = read(&f);
    check(
        &higher,
        610.,
        6,
        [[0., 0.], [175., 0.], [175., 610.], [0., 610.]],
        [[0., 170., 230.], [0., 170., 840.]],
    );
    f.undo();
    let bound = read(&f);
    check(
        &bound,
        540.,
        5,
        [[0., 0.], [175., 0.], [175., 540.], [0., 540.]],
        [[0., 170., 230.], [0., 170., 770.]],
    );
    assert_eq!(higher.members[1], bound.members[1], "the beam is untouched");

    // An approved numbering freezes the joint, as it freezes the layout edit.
    let token = text(&f.ok(&owned("preview-numbering", &[])), "preview_token");
    f.ok(&owned(
        "approve-numbering",
        &["--preview-token", &token, "--op-id", APPROVE],
    ));
    let approved = f.head();
    assert_eq!(
        f.rejected(&edit(FROZEN, "111.4", "111.4")),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(f.head(), approved);
}

#[test]
fn a_bound_owner_is_visible_to_a_later_command_in_the_same_atomic_batch() {
    let f = frame("360");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let result = f.ok(&joint_with(&f, &base, false, true));
    assert_eq!(text(&result, "outcome"), "batch_committed");
    let groups = f.groups();
    assert_eq!(groups.len(), 1);
    assert_eq!(text(&groups[0], "id"), ROWS);
    assert_eq!(strings(&groups[0], "row_spacings_mm"), ["100"]);
    assert_eq!(strings(&groups[0], "spacings_mm"), ["70", "70", "70", "70"]);
    assert_eq!(text(&groups[0], "count"), "10");
}

#[test]
fn an_extension_of_a_single_station_cannot_change_a_claimed_preserved_offset() {
    let f = frame("360");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&joint_with(&f, &base, true, false));
    let before = read(&f);
    assert_eq!(
        strings(&before.groups[0], "spacings_mm"),
        Vec::<String>::new()
    );
    assert_eq!(text(&before.groups[0], "count"), "2");
    assert_eq!(
        f.rejected(&owned(
            "preview-end-plate",
            &[
                "--target",
                OWNER,
                "--extension-above",
                "160",
                "--extension-below",
                "90",
            ]
        )),
        "INVALID_ARGUMENT"
    );
    assert_eq!(f.rejected(&edit(EDIT, "160", "90")), "INVALID_ARGUMENT");
    assert_eq!(read(&f), before);
}

#[test]
fn a_pitched_pattern_cannot_shrink_to_one_station_and_lose_its_pitch() {
    let f = frame("180");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&joint(&f, &base));
    let before = read(&f);
    assert_eq!(
        strings(&before.groups[0], "spacings_mm"),
        ["70", "70", "70", "70"]
    );
    assert_eq!(text(&before.groups[0], "count"), "10");
    assert_eq!(
        f.rejected(&owned(
            "preview-end-plate",
            &[
                "--target",
                OWNER,
                "--extension-above",
                "40",
                "--extension-below",
                "40",
            ]
        )),
        "INVALID_ARGUMENT"
    );
    assert_eq!(f.rejected(&edit(EDIT, "40", "40")), "INVALID_ARGUMENT");
    assert_eq!(read(&f), before);
}

#[test]
fn a_shared_canonical_plate_is_refused_by_preview_and_commit() {
    let f = frame("360");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&joint(&f, &base));
    let instance = "019a7bf0-0000-7000-8000-000000965230";
    f.ok(&owned(
        "copy-instance",
        &["--id", PLATE, "--new-id", instance, "--offset", "1000,0,0"],
    ));
    let before = read(&f);
    assert_eq!(before.plates.len(), 2);
    assert_eq!(
        f.rejected(&owned(
            "preview-end-plate",
            &[
                "--target",
                OWNER,
                "--extension-above",
                "160",
                "--extension-below",
                "90",
            ]
        )),
        "UNSUPPORTED_GEOMETRY"
    );
    assert_eq!(f.rejected(&edit(EDIT, "160", "90")), "UNSUPPORTED_GEOMETRY");
    assert_eq!(read(&f), before);
    // The existing valid operation is still available once the shared instance is gone.
    f.ok(&owned("delete-element", &["--id", instance]));
    assert_eq!(
        text(&f.ok(&edit(EDIT2, "160", "90")), "outcome"),
        "end_plate_extensions_committed"
    );
}
