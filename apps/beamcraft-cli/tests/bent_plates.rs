// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, MPL-2.0. Expected volumes are the closed forms of the
// mid-surface invariance (the thickness times the developed blank area), never production math.

//! A10 end to end through the real `beamcraft` binary: `bend-plate` appends a fold or a roll
//! record to a stored plate, the bent body and its quantities are rebuilt in the same
//! transaction, the unfolded outline stays the authored contour, the refusals change nothing,
//! and a copy and the workspace undo keep the records exact.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support;

use beamcraft_json::Json;
use std::process::Command;

const FOLD_OP: &str = "019a7bf0-0000-7000-8000-0000000000a1";
const ROLL_OP: &str = "019a7bf0-0000-7000-8000-0000000000a2";
const OVERLAP_OP: &str = "019a7bf0-0000-7000-8000-0000000000a3";
const UNDO_OP: &str = "019a7bf0-0000-7000-8000-0000000000a4";
const FOLD_HOST_OP: &str = "019a7bf0-0000-7000-8000-0000000000b1";
const ROLL_HOST_OP: &str = "019a7bf0-0000-7000-8000-0000000000b2";
const HOLE_OP: &str = "019a7bf0-0000-7000-8000-0000000000a5";
const HOLE_OP_2: &str = "019a7bf0-0000-7000-8000-0000000000a6";
const HOLE_OP_3: &str = "019a7bf0-0000-7000-8000-0000000000a7";
const HOLE_OP_4: &str = "019a7bf0-0000-7000-8000-0000000000a8";
/// The fold of the turned plate a bolt group lists without drilling it.
const FOLD_OP_2: &str = "019a7bf0-0000-7000-8000-0000000000a9";
const GROUP: &str = "019a7bf0-0000-7000-8000-0000000000e1";
const SYNTHETIC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/libraries/synthetic-fasteners.usda"
);

fn ok(f: &support::StoreFixture, command: &str, extra: &[&str]) -> Json {
    let (code, body) = f.run(command, extra);
    assert_eq!(code, 0, "{command} {extra:?}: {body:?}");
    body
}

fn refused(f: &support::StoreFixture, command: &str, extra: &[&str]) {
    let before = ok(f, "open-revision", &[]);
    let (code, body) = f.run(command, extra);
    assert_eq!(code, 2, "{command} {extra:?}: {body:?}");
    assert_eq!(
        before,
        ok(f, "open-revision", &[]),
        "{command} changed the store"
    );
}

fn text(j: &Json, key: &str) -> String {
    j.get(key).unwrap().string().unwrap().to_owned()
}

fn at<'a>(j: &'a Json, path: &[&str]) -> &'a Json {
    path.iter().fold(j, |j, k| j.get(k).unwrap())
}

fn num(j: &Json, path: &[&str]) -> f64 {
    at(j, path)
        .float()
        .unwrap_or_else(|error| panic!("path {path:?} is not a number in {j:?}: {error:?}"))
}

fn list<'a>(j: &'a Json, key: &str) -> &'a [Json] {
    j.get(key)
        .unwrap_or_else(|_| panic!("key {key} missing from {j:?}"))
        .array()
        .unwrap_or_else(|error| panic!("key {key} is not an array in {j:?}: {error:?}"))
}

fn plates(f: &support::StoreFixture) -> Vec<Json> {
    list(&ok(f, "inspect-elements", &[]), "plates").to_vec()
}

fn by_id<'a>(plates: &'a [Json], id: &str) -> &'a Json {
    plates
        .iter()
        .find(|p| text(p, "element_id") == id)
        .unwrap_or_else(|| panic!("plate {id} is not listed"))
}

fn volume_mm3(plate: &Json) -> f64 {
    num(plate, &["quantities", "volume", "mm3"])
}

fn create(f: &support::StoreFixture, along: &str, across: &str, name: &str) -> String {
    let created = ok(
        f,
        "create-plate",
        &[
            "--width",
            along,
            "--length",
            across,
            "--thickness",
            "2",
            "--name",
            name,
        ],
    );
    text(at(&created, &["plate"]), "element_id")
}

fn bend(f: &support::StoreFixture, id: &str, extra: &[&str]) -> Json {
    let mut args = vec!["--id", id];
    args.extend_from_slice(extra);
    ok(f, "bend-plate", &args)
}

#[test]
fn a_fold_records_the_bend_and_keeps_the_unfold() {
    let f = support::StoreFixture::new("a10-fold");
    let id = create(&f, "1000", "2000", "Folded");

    // The blank is the developed mid-surface outline; one right-angle fold on r 8 through the
    // middle keeps the volume at t x blank area = 2 x 1000 x 2000.
    let applied = bend(
        &f,
        &id,
        &[
            "--operation-id",
            FOLD_OP,
            "--op-id",
            FOLD_HOST_OP,
            "--kind",
            "fold",
            "--point-a",
            "0,1000,0",
            "--point-b",
            "1000,1000,0",
            "--radius",
            "8",
            "--angle-rad",
            "1.5707963267948966",
        ],
    );
    assert_eq!(text(&applied, "outcome"), "bend_applied");
    let listed = plates(&f);
    let plate = by_id(&listed, &id);
    let volume = volume_mm3(plate);
    assert!((volume - 4_000_000.0).abs() <= 8_000.0, "volume {volume}");
    // The unfold is the authored contour: the inspection reports it as the outline source and
    // the bend record carries its parameters.
    assert_eq!(text(plate, "outline"), "contour");
    assert_eq!(list(plate, "contour_points_mm").len(), 4);
    let bends = list(plate, "bends");
    assert_eq!(bends.len(), 1);
    assert_eq!(text(&bends[0], "bend"), "fold");
    assert_eq!(text(&bends[0], "operation_id"), FOLD_OP);
    // The reported angle is the authored right angle at full precision, and the reported value
    // is the authored radius: a wrong sign, a dropped field or a re-scaled angle must fail, not
    // only a volume change. The authored argument "1.5707963267948966" parses to FRAC_PI_2.
    assert_eq!(num(&bends[0], &["angle_rad"]), core::f64::consts::FRAC_PI_2);
    let values = list(&bends[0], "values_mm");
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].float().unwrap(), 8.0);

    // A retry with the same operation identity replays the recorded result and writes nothing.
    let replay = bend(
        &f,
        &id,
        &[
            "--operation-id",
            FOLD_OP,
            "--op-id",
            FOLD_HOST_OP,
            "--kind",
            "fold",
            "--point-a",
            "0,1000,0",
            "--point-b",
            "1000,1000,0",
            "--radius",
            "8",
            "--angle-rad",
            "1.5707963267948966",
        ],
    );
    assert_eq!(text(&replay, "outcome"), "bend_replayed");

    // A second fold whose bend region overlaps the first is refused with the store unchanged.
    refused(
        &f,
        "bend-plate",
        &[
            "--id",
            &id,
            "--operation-id",
            OVERLAP_OP,
            "--kind",
            "fold",
            "--point-a",
            "0,1001,0",
            "--point-b",
            "1000,1001,0",
            "--radius",
            "8",
            "--angle-rad",
            "1.5707963267948966",
        ],
    );

    // One command is one undo unit: a personal workspace holds the draft, the bend is applied
    // in it, and the undo rolls the bent body back to the flat plate.
    let draft = f.root.join("draft");
    std::fs::create_dir(&draft).unwrap();
    let draft = draft.to_str().unwrap().to_owned();
    ok(&f, "create-workspace", &["--workspace-dir", &draft]);
    let in_draft = |command: &str, extra: &[&str]| {
        let (code, body) = support::StoreFixture::run_in(&draft, command, extra);
        assert_eq!(code, 0, "{command} {extra:?}: {body:?}");
        body
    };
    let draft_id = text(
        at(
            &in_draft(
                "create-plate",
                &[
                    "--width",
                    "1000",
                    "--length",
                    "2000",
                    "--thickness",
                    "2",
                    "--name",
                    "Draft",
                ],
            ),
            &["plate"],
        ),
        "element_id",
    );
    in_draft(
        "bend-plate",
        &[
            "--id",
            &draft_id,
            "--operation-id",
            UNDO_OP,
            "--kind",
            "fold",
            "--point-a",
            "0,1000,0",
            "--point-b",
            "1000,1000,0",
            "--radius",
            "8",
            "--angle-rad",
            "1.5707963267948966",
        ],
    );
    let bent = in_draft("inspect-elements", &[]);
    let bent_volume = volume_mm3(by_id(list(&bent, "plates"), &draft_id));
    assert!(
        (bent_volume - 4_000_000.0).abs() <= 8_000.0,
        "bent draft volume {bent_volume}"
    );
    // The undo takes no store: it rolls the draft workspace itself.
    let mut undo = Command::new(env!("CARGO_BIN_EXE_beamcraft"));
    undo.args(["undo-workspace", "--workspace-dir", draft.as_str()]);
    let undo = undo.output().unwrap();
    assert!(
        undo.status.success(),
        "{}",
        String::from_utf8_lossy(&undo.stdout)
    );
    let flat = in_draft("inspect-elements", &[]);
    let flat_plate = by_id(list(&flat, "plates"), &draft_id);
    assert_eq!(list(flat_plate, "bends").len(), 0);
    let flat_volume = volume_mm3(flat_plate);
    assert!(
        (flat_volume - 4_000_000.0).abs() <= 1e-6,
        "flat volume {flat_volume}"
    );
}

#[test]
fn a_roll_records_the_cylinder_and_a_copy_keeps_it() {
    let f = support::StoreFixture::new("a10-roll");
    let id = create(&f, "1000", "20", "Rolled");

    // The 20 mm developed length wraps the r 8 cylinder over 20/9 rad; the volume stays
    // t x blank area = 2 x 1000 x 20.
    bend(
        &f,
        &id,
        &[
            "--operation-id",
            ROLL_OP,
            "--op-id",
            ROLL_HOST_OP,
            "--kind",
            "roll",
            "--point-a",
            "0,0,0",
            "--point-b",
            "1000,0,0",
            "--radius",
            "8",
        ],
    );
    let rolled_list = plates(&f);
    let plate = by_id(&rolled_list, &id);
    let volume = volume_mm3(plate);
    assert!((volume - 40_000.0).abs() <= 600.0, "volume {volume}");
    let bends = list(plate, "bends");
    assert_eq!(bends.len(), 1);
    assert_eq!(text(&bends[0], "bend"), "roll");

    // A roll never joins a plate that already carries a bend.
    refused(
        &f,
        "bend-plate",
        &[
            "--id",
            &id,
            "--operation-id",
            OVERLAP_OP,
            "--kind",
            "roll",
            "--point-a",
            "0,0,0",
            "--point-b",
            "1000,0,0",
            "--radius",
            "9",
        ],
    );

    // A copy carries the same record with a fresh identity and the same bent body.
    let copy = ok(&f, "copy-element", &["--id", &id, "--name", "Rolled copy"]);
    let copy_id = text(at(&copy, &["element"]), "element_id");
    let copied_list = plates(&f);
    let copied = by_id(&copied_list, &copy_id);
    let copy_bends = list(copied, "bends");
    assert_eq!(copy_bends.len(), 1);
    assert_eq!(text(&copy_bends[0], "bend"), "roll");
    assert_ne!(text(&copy_bends[0], "operation_id"), ROLL_OP);
    let copy_volume = volume_mm3(copied);
    assert!(
        (copy_volume - volume).abs() <= 1.0,
        "{copy_volume} vs {volume}"
    );
}

/// A 1000 x 2000 x 2 blank folded 90 degrees on r 8 about `y = 1000`: the first leg lies in
/// `z = 0` up to `y = 1000 - 9 pi/4`, the second rises from `(1000 - 9 pi/4 + 9, 9)`.
fn folded(f: &support::StoreFixture, name: &str) -> String {
    let id = create(f, "1000", "2000", name);
    bend(
        f,
        &id,
        &[
            "--operation-id",
            FOLD_OP,
            "--kind",
            "fold",
            "--point-a",
            "0,1000,0",
            "--point-b",
            "1000,1000,0",
            "--radius",
            "8",
            "--angle-rad",
            "1.5707963267948966",
        ],
    );
    id
}

/// The area of the regular inscribed polygon of radius `radius` that a hole of the inspection
/// lists: a round hole's area as an independent closed form.
fn ngon_area(hole: &Json, radius: f64) -> f64 {
    let sides = hole.array().unwrap().len() as f64;
    0.5 * sides * radius * radius * (core::f64::consts::TAU / sides).sin()
}

fn hole_count(plate: &Json) -> u64 {
    at(plate, &["hole_count"]).unsigned().unwrap()
}

/// One plate of the store's inspection, owned.
fn plate_of(f: &support::StoreFixture, id: &str) -> Json {
    by_id(&plates(f), id).clone()
}

/// A hole record of a bent plate is a hole of the developed blank (item 6a, the foundation
/// of the directional pass): `add-hole` in developed coordinates drills the flat leg that
/// contains the hole and only that leg, a hole in a bend region or over a blank edge refuses,
/// `remove-hole` takes a record out, and a bolt group that generates holes does not drill a
/// folded plate.
#[test]
fn a_hole_record_of_a_bent_plate_is_a_hole_of_the_developed_blank() {
    let f = support::StoreFixture::new("a10-developed-hole");
    let id = folded(&f, "Folded");
    let bent = volume_mm3(by_id(&plates(&f), &id));

    // Inside the first leg: cut normal to it, and the body loses the hole's prism.
    ok(
        &f,
        "add-hole",
        &[
            "--id",
            &id,
            "--operation-id",
            HOLE_OP,
            "--hole-round",
            "500,500,22",
        ],
    );
    let plate = &plate_of(&f, &id);
    assert_eq!(hole_count(plate), 1);
    let holes = list(plate, "holes_mm");
    assert_eq!(holes.len(), 1);
    assert_eq!(holes[0].array().unwrap().len(), 36);
    let removed = bent - volume_mm3(plate);
    assert!(
        (removed - ngon_area(&holes[0], 11.0) * 2.0).abs() <= 1e-6 * removed,
        "{removed}"
    );
    assert_eq!(list(plate, "bends").len(), 1);

    // The second leg too: 30 mm up it from the end of the bend region.
    let up = 1000.0 + 9.0 * core::f64::consts::FRAC_PI_4 + 30.0;
    ok(
        &f,
        "add-hole",
        &[
            "--id",
            &id,
            "--operation-id",
            HOLE_OP_2,
            "--hole-round",
            &format!("500,{up},22"),
        ],
    );
    let plate = &plate_of(&f, &id);
    assert_eq!(hole_count(plate), 2);
    let removed = bent - volume_mm3(plate);
    assert!(
        (removed - 2.0 * ngon_area(&list(plate, "holes_mm")[0], 11.0) * 2.0).abs()
            <= 1e-6 * removed,
        "{removed}"
    );

    // A second hole of the first leg: both are cut through that leg together.
    ok(
        &f,
        "add-hole",
        &[
            "--id",
            &id,
            "--operation-id",
            HOLE_OP_4,
            "--hole-round",
            "800,500,22",
        ],
    );
    let plate = &plate_of(&f, &id);
    assert_eq!(hole_count(plate), 3);
    let removed = bent - volume_mm3(plate);
    assert!(
        (removed - 3.0 * ngon_area(&list(plate, "holes_mm")[0], 11.0) * 2.0).abs()
            <= 1e-6 * removed,
        "{removed}"
    );

    // In a bend region, or over the blank's end: refused, and the store is unchanged.
    refused(
        &f,
        "add-hole",
        &[
            "--id",
            &id,
            "--operation-id",
            HOLE_OP_3,
            "--hole-round",
            "500,1005,22",
        ],
    );
    refused(
        &f,
        "add-hole",
        &[
            "--id",
            &id,
            "--operation-id",
            HOLE_OP_3,
            "--hole-round",
            "5,500,22",
        ],
    );
    refused(
        &f,
        "cut-by-plane",
        &[
            "--id",
            &id,
            "--operation-id",
            HOLE_OP_3,
            "--point",
            "0,500,0",
            "--normal",
            "0,1,0",
            "--keep",
            "positive",
        ],
    );

    // A record leaves again by its identity.
    ok(&f, "remove-hole", &["--id", &id, "--operation-id", HOLE_OP]);
    assert_eq!(hole_count(by_id(&plates(&f), &id)), 2);

    // A bolt group that generates holes does not drill the folded plate: its decision reads
    // the developed outline's box in the flat. With `none` the group connects the plate. The
    // row bears on the first leg at `y = 250` and runs up through the lid above it.
    let lid = text(
        at(
            &ok(
                &f,
                "create-plate",
                &[
                    "--width",
                    "1000",
                    "--length",
                    "500",
                    "--thickness",
                    "10",
                    "--name",
                    "Lid",
                ],
            ),
            &["plate"],
        ),
        "element_id",
    );
    let group = [
        "--name",
        "G",
        "--new-id",
        GROUP,
        "--parts",
        &format!("{id},{lid}"),
        "--fastener-library",
        SYNTHETIC,
        "--designation",
        "SYN-BOLT-12x50",
        "--point1",
        "0,250,0",
        "--point2",
        "600,250,0",
        "--plane-normal",
        "0,0,1",
        "--offset-start",
        "100",
        "--spacings",
        "150",
    ];
    let before = ok(&f, "open-revision", &[]);
    let (code, body) = f.run("create-bolt-group", &group);
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "code"), "UNSUPPORTED_GEOMETRY", "{body:?}");
    assert_eq!(ok(&f, "open-revision", &[]), before);
    let quiet = ok(
        &f,
        "create-bolt-group",
        &[&group[..], &["--hole-mode", "none"]].concat(),
    );
    assert_eq!(text(&quiet, "outcome"), "bolt_group_committed");
    assert_eq!(hole_count(by_id(&plates(&f), &id)), 2);
}

/// A bolt group's generated holes stay with the group (A14.4): it regenerates them on the
/// flat plates it listed and cannot serve a folded one. A fold of a listed plate refuses with
/// the store unchanged until the group gives its holes up — also for a plate the group listed
/// without drilling it, whose edge a bearing ring finds while the axes miss its sheet, and for
/// an instance of that plate. A hole group (hole mode `only`, no fastener) is refused the same
/// way.
#[test]
fn a_fold_refuses_a_plate_whose_holes_a_bolt_group_owns() {
    // A bolt group drills with the clearance of its fastener's definition and gives its holes
    // up through its hole mode.
    fold_waits_for_the_group(
        "a10-owned-holes",
        &[
            "--fastener-library",
            SYNTHETIC,
            "--designation",
            "SYN-BOLT-12x50",
        ],
        (
            "update-bolt-group",
            &["--target", GROUP, "--hole-mode", "none"],
        ),
    );
    // A hole group names no fastener and drills its own diameter; it leaves by deletion.
    fold_waits_for_the_group(
        "a10-owned-holes-of-a-hole-group",
        &["--hole-mode", "only", "--hole-diameter", "26"],
        ("delete-element", &["--id", GROUP]),
    );
}

/// One store with a low plate and a turned one lying on it; the group created with `group`
/// behind the common arguments lists both. The fold of either plate, and of the turned one
/// while the group lists an instance of it, refuses until the group is silenced by `silence`.
fn fold_waits_for_the_group(store: &str, group: &[&str], silence: (&str, &[&str])) {
    let f = support::StoreFixture::new(store);
    let part = |name: &str, origin: &str| {
        let created = ok(
            &f,
            "create-plate",
            &[
                "--width",
                "1000",
                "--length",
                "500",
                "--thickness",
                "10",
                "--translation",
                origin,
                "--name",
                name,
            ],
        );
        text(at(&created, &["plate"]), "element_id")
    };
    let low = part("Low", "0,-100,0");
    // Turned 45 degrees about its z axis, lying on the low plate. The row runs 2 mm beside its
    // edge: the axes cross its box and the first fastener's bearing ring finds the edge, but
    // the axes pass the sheet by, so the group lists it without drilling it.
    let turned = text(
        at(
            &ok(
                &f,
                "create-plate",
                &[
                    "--width",
                    "1000",
                    "--length",
                    "1000",
                    "--thickness",
                    "10",
                    "--translation",
                    "0,0,10",
                    "--orientation-xyzw",
                    "0,0,0.3826834323650898,0.9238795325112867",
                    "--name",
                    "Turned",
                ],
            ),
            &["plate"],
        ),
        "element_id",
    );
    let parts = format!("{low},{turned}");
    let mut drilling: Vec<&str> = vec![
        "--name",
        "G",
        "--new-id",
        GROUP,
        "--parts",
        &parts,
        "--point1",
        "0,98,0",
        "--point2",
        "600,98,0",
        "--plane-normal",
        "0,0,1",
        "--offset-start",
        "100",
        "--spacings",
        "150",
    ];
    drilling.extend_from_slice(group);
    ok(&f, "create-bolt-group", &drilling);
    assert_eq!(hole_count(&plate_of(&f, &low)), 2);
    assert_eq!(hole_count(&plate_of(&f, &turned)), 0);
    // The right-angle fold of this test, for `plate` under `operation`.
    fn fold_of<'a>(plate: &'a str, operation: &'a str) -> Vec<&'a str> {
        vec![
            "--id",
            plate,
            "--operation-id",
            operation,
            "--kind",
            "fold",
            "--point-a",
            "0,250,0",
            "--point-b",
            "1000,250,0",
            "--radius",
            "8",
            "--angle-rad",
            "1.5707963267948966",
        ]
    }
    let fold = fold_of(&low, FOLD_OP);
    let fold_turned = fold_of(&turned, FOLD_OP_2);
    let before = ok(&f, "open-revision", &[]);
    for command in [&fold, &fold_turned] {
        let (code, body) = f.run("bend-plate", command);
        assert_eq!(code, 2, "{command:?}");
        assert_eq!(text(&body, "code"), "DEPENDENCY_CONFLICT", "{command:?}");
    }
    assert_eq!(ok(&f, "open-revision", &[]), before);
    // The group may list an instance of the plate instead of the plate itself: bending the
    // plate folds the instance with it, so the fold waits for the group either way.
    let twin = text(
        at(
            &ok(&f, "copy-instance", &["--id", turned.as_str()]),
            &["element"],
        ),
        "element_id",
    );
    let relisted = format!("{low},{twin}");
    ok(
        &f,
        "update-bolt-group",
        &["--target", GROUP, "--parts", &relisted],
    );
    assert_eq!(hole_count(&plate_of(&f, &twin)), 0);
    let (code, body) = f.run("bend-plate", &fold_turned);
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "code"), "DEPENDENCY_CONFLICT", "{body:?}");
    // The group gives its holes up; the plates then fold, without them.
    ok(&f, silence.0, silence.1);
    assert_eq!(hole_count(&plate_of(&f, &low)), 0);
    ok(&f, "bend-plate", &fold);
    ok(&f, "bend-plate", &fold_turned);
    let folded = &plate_of(&f, &low);
    assert_eq!(hole_count(folded), 0);
    assert_eq!(list(folded, "bends").len(), 1);
    // The listed plate folds with its instance.
    assert_eq!(list(&plate_of(&f, &twin), "bends").len(), 1);
}

/// The fold reads the records of the bolt groups of the head and none of their world geometry:
/// a plate with a contour out of `z = 0`, which the bolt slice refuses to serve, does not stop
/// another plate from folding.
#[test]
fn a_fold_beside_a_framed_plate_commits() {
    let f = support::StoreFixture::new("a10-fold-beside-a-framed-plate");
    ok(
        &f,
        "create-plate",
        &[
            "--name",
            "Framed",
            "--contour",
            "0,0,0;200,0,100;200,100,100;0,100,0",
            "--thickness",
            "10",
        ],
    );
    let id = folded(&f, "Folded");
    assert_eq!(list(&plate_of(&f, &id), "bends").len(), 1);
}

const PASS_OP: &str = "019a7bf0-0000-7000-8000-0000000000c1";
const PASS_HOST_OP: &str = "019a7bf0-0000-7000-8000-0000000000d1";
const PASS_OP_2: &str = "019a7bf0-0000-7000-8000-0000000000c2";
const PASS_HOST_OP_2: &str = "019a7bf0-0000-7000-8000-0000000000d2";
/// The unit diagonal of `+y` and `+z`.
const DIAGONAL: &str = "0,0.7071067811865476,0.7071067811865476";

/// The arguments of one `cut-by-pass` of record `operation` and request `host`.
fn pass<'a>(id: &'a str, operation: &'a str, host: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["--id", id, "--operation-id", operation, "--op-id", host];
    args.extend_from_slice(extra);
    args
}

/// A local pass cuts one leg: the hole is an ordinary record of the developed blank, centred
/// where the axis crosses the leg, the body loses the hole's prism, and a retry replays.
#[test]
fn a_local_pass_cuts_one_leg_and_replays() {
    let f = support::StoreFixture::new("a10-pass-local");
    let id = folded(&f, "Folded");
    let bent = volume_mm3(by_id(&plates(&f), &id));
    let extra = [
        "--point",
        "500,500,1",
        "--direction",
        "0,0,-1",
        "--depth",
        "4",
        "--diameter",
        "22",
    ];
    let applied = ok(&f, "cut-by-pass", &pass(&id, PASS_OP, PASS_HOST_OP, &extra));
    assert_eq!(text(&applied, "outcome"), "cut_by_pass_applied");
    let portions = list(&applied, "portions");
    assert_eq!(portions.len(), 1);
    assert_eq!(at(&portions[0], &["portion"]).unsigned().unwrap(), 0);
    assert_eq!(text(&portions[0], "operation_id"), PASS_OP);
    let centre = list(&portions[0], "centre_mm");
    assert_eq!(
        (centre[0].float().unwrap(), centre[1].float().unwrap()),
        (500.0, 500.0)
    );
    let plate = &plate_of(&f, &id);
    assert_eq!(hole_count(plate), 1);
    let records = list(plate, "hole_records");
    assert_eq!(records.len(), 1);
    assert_eq!(text(&records[0], "operation_id"), PASS_OP);
    let removed = bent - volume_mm3(plate);
    assert!(
        (removed - ngon_area(&list(plate, "holes_mm")[0], 11.0) * 2.0).abs() <= 1e-6 * removed,
        "{removed}"
    );
    // The same request again replays the recorded result and writes nothing.
    let before = ok(&f, "open-revision", &[]);
    let replay = ok(&f, "cut-by-pass", &pass(&id, PASS_OP, PASS_HOST_OP, &extra));
    assert_eq!(text(&replay, "outcome"), "cut_by_pass_replayed");
    assert_eq!(ok(&f, "open-revision", &[]), before);
}

/// The maintainer's own example: a diagonal pass through the first leg reaches the second
/// only when it runs deep enough. Each hole sits at the closed-form position of the developed
/// blank, the second record derives its identity from the first, and both are ordinary hole
/// records.
#[test]
fn a_deeper_pass_reaches_the_second_leg_and_a_local_one_does_not() {
    let f = support::StoreFixture::new("a10-pass-deep");
    let id = folded(&f, "Folded");
    let bent = volume_mm3(by_id(&plates(&f), &id));
    // The diagonal starts 6 mm under the first leg and meets its mid-surface at `y = 900`.
    let local = ok(
        &f,
        "cut-by-pass",
        &pass(
            &id,
            PASS_OP,
            PASS_HOST_OP,
            &[
                "--point",
                "500,894,-6",
                "--direction",
                DIAGONAL,
                "--depth",
                "20",
                "--diameter",
                "22",
            ],
        ),
    );
    assert_eq!(list(&local, "portions").len(), 1);
    assert_eq!(hole_count(by_id(&plates(&f), &id)), 1);
    let deep = ok(
        &f,
        "cut-by-pass",
        &pass(
            &id,
            PASS_OP_2,
            PASS_HOST_OP_2,
            &[
                "--point",
                "300,894,-6",
                "--direction",
                DIAGONAL,
                "--depth",
                "170",
                "--diameter",
                "22",
            ],
        ),
    );
    let portions = list(&deep, "portions");
    assert_eq!(portions.len(), 2);
    let ids: Vec<String> = portions
        .iter()
        .map(|portion| text(portion, "operation_id"))
        .collect();
    assert_eq!(ids[0], PASS_OP_2);
    assert_ne!(ids[1], PASS_OP_2);
    // Closed forms of the deep pass, on the line `x = 300`: the first hole where the 45-degree
    // line `z = y - 900` meets `z = 0`; the second where it meets the second leg's mid-plane,
    // `y = tangent + 9`, which is `z - 9` up the leg from the end of the bend region.
    let (mid, half) = (9.0, core::f64::consts::FRAC_PI_4);
    let leg = 1000.0 - mid * half + mid;
    let centres = [
        [300.0, 900.0],
        [300.0, 1000.0 + mid * half + (leg - 900.0 - mid)],
    ];
    for (portion, centre) in portions.iter().zip(centres) {
        let found = list(portion, "centre_mm");
        assert!(
            (found[0].float().unwrap() - centre[0]).abs() <= 1e-9
                && (found[1].float().unwrap() - centre[1]).abs() <= 1e-9,
            "{found:?} vs {centre:?}"
        );
    }
    let plate = &plate_of(&f, &id);
    assert_eq!(hole_count(plate), 3);
    let records = list(plate, "hole_records");
    assert_eq!(
        records
            .iter()
            .map(|record| text(record, "operation_id"))
            .collect::<Vec<_>>(),
        vec![PASS_OP.to_owned(), PASS_OP_2.to_owned(), ids[1].clone(),]
    );
    let removed = bent - volume_mm3(plate);
    assert!(
        (removed - 3.0 * ngon_area(&list(plate, "holes_mm")[0], 11.0) * 2.0).abs()
            <= 1e-6 * removed,
        "{removed}"
    );
    // Each hole is an ordinary record: `remove-hole` takes the second leg's out by itself.
    ok(&f, "remove-hole", &["--id", &id, "--operation-id", &ids[1]]);
    assert_eq!(hole_count(by_id(&plates(&f), &id)), 2);
}

/// A pass that cannot be served refuses with its code and changes nothing; the flat-plate
/// operations stay refused on a bent plate, so no general cut is admitted.
#[test]
fn a_pass_that_cannot_be_served_changes_nothing() {
    let f = support::StoreFixture::new("a10-pass-refusals");
    let id = folded(&f, "Folded");
    let flat = create(&f, "1000", "2000", "Flat");
    let refused_with = |id: &str, code: &str, extra: &[&str]| {
        let before = ok(&f, "open-revision", &[]);
        let (exit, body) = f.run("cut-by-pass", &pass(id, PASS_OP, PASS_HOST_OP, extra));
        assert_eq!(exit, 2, "{extra:?}: {body:?}");
        assert_eq!(text(&body, "code"), code, "{extra:?}");
        assert_eq!(ok(&f, "open-revision", &[]), before, "{extra:?}");
    };
    // (target, code, point, direction, depth). The pass meets nothing, once from above the
    // first leg and once nearly parallel to it, just beyond its free edge and stopped short of
    // it; it ends inside the first leg; it crosses the bend region in the corner between the
    // legs; it meets the first leg 75 degrees off its normal; it runs in the mid-surface of the
    // first leg; it cuts the first leg and meets the second through the second leg's far edge
    // although the axis crosses that leg beyond its end; a flat plate is not cut by a pass; a
    // zero depth and a zero direction are argument errors.
    for (target, code, point, direction, depth) in [
        (&id, "INVALID_ARGUMENT", "500,500,50", "0,0,-1", "10"),
        (&id, "INVALID_ARGUMENT", "500,-5,0.5", "0,0.96,-0.28", "3"),
        (&id, "UNSUPPORTED_GEOMETRY", "500,500,1", "0,0,-1", "1.5"),
        (&id, "UNSUPPORTED_GEOMETRY", "500,996,-6", "0,0,1", "20"),
        (
            &id,
            "UNSUPPORTED_GEOMETRY",
            "500,800,1",
            "0,0.9659258262890683,-0.25881904510252074",
            "40",
        ),
        (&id, "UNSUPPORTED_GEOMETRY", "500,100,0", "0,1,0", "300"),
        (
            &id,
            "UNSUPPORTED_GEOMETRY",
            "500,419.5,-6",
            "0,0.5,0.8660254037844386",
            "1200",
        ),
        (&flat, "UNSUPPORTED_GEOMETRY", "500,500,1", "0,0,-1", "4"),
        (&id, "INVALID_ARGUMENT", "500,500,1", "0,0,-1", "0"),
        (&id, "INVALID_ARGUMENT", "500,500,1", "0,0,0", "4"),
    ] {
        refused_with(
            target,
            code,
            &[
                "--point",
                point,
                "--direction",
                direction,
                "--depth",
                depth,
                "--diameter",
                "22",
            ],
        );
    }
    // The general cuts stay refused on a bent plate: a polygon cut is not admitted.
    refused(
        &f,
        "cut-by-polygon",
        &[
            "--id",
            &id,
            "--operation-id",
            HOLE_OP_3,
            "--polygon",
            "100,100;200,100;200,200;100,200",
        ],
    );
}
