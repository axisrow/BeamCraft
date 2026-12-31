// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic scenarios; the dimensions follow no standard, MPL-2.0.

//! The rib an end plate owns and the two sides of one column, through the real `beamcraft`
//! binary (issue 947.4). A rib is a haunch plate under the beam, welded to it by one fillet
//! workshop weld; its owner edit rewrites its contour in one revision and nothing else. The
//! fastener is the shipped synthetic library's. The dimensions are synthetic and imply no design.

use super::{Fixture, Json, Limits, SYNTHETIC, WASHERED, at, fs, list, owned, text};

const COLUMN: &str = "019a7bf0-0000-7000-8000-000000966101";
const BEAM: &str = "019a7bf0-0000-7000-8000-000000966102";
const PLATE: &str = "019a7bf0-0000-7000-8000-000000966103";
const WELD: &str = "019a7bf0-0000-7000-8000-000000966104";
const ROWS: &str = "019a7bf0-0000-7000-8000-000000966105";
const OWNER: &str = "019a7bf0-0000-7000-8000-000000966106";
const RIB: &str = "019a7bf0-0000-7000-8000-000000966107";
const RIB_WELD: &str = "019a7bf0-0000-7000-8000-000000966108";
const RIB_RECORD: &str = "019a7bf0-0000-7000-8000-000000966109";
const BEAM2: &str = "019a7bf0-0000-7000-8000-000000966201";
const PLATE2: &str = "019a7bf0-0000-7000-8000-000000966202";
const WELD2: &str = "019a7bf0-0000-7000-8000-000000966203";
const ROWS2: &str = "019a7bf0-0000-7000-8000-000000966204";
const OWNER2: &str = "019a7bf0-0000-7000-8000-000000966205";
const RIB2: &str = "019a7bf0-0000-7000-8000-000000966206";
const RIB_WELD2: &str = "019a7bf0-0000-7000-8000-000000966207";
const RIB_RECORD2: &str = "019a7bf0-0000-7000-8000-000000966208";
const BEAM4: &str = "019a7bf0-0000-7000-8000-00000096640a";
const PLATE4: &str = "019a7bf0-0000-7000-8000-000000966406";
const WELD4: &str = "019a7bf0-0000-7000-8000-000000966407";
const ROWS4: &str = "019a7bf0-0000-7000-8000-000000966408";
const OWNER4: &str = "019a7bf0-0000-7000-8000-000000966409";
const SIDES: &str = "019a7bf0-0000-7000-8000-000000966301";
const OTHER: &str = "019a7bf0-0000-7000-8000-000000966302";
const OP: &str = "019a7bf0-0000-7000-8000-0000009665";
const DRIVEN: [&str; 4] = [RIB, RIB2, RIB_WELD, RIB_WELD2];

fn op(n: usize) -> String {
    format!("{OP}{n:02}")
}

/// One column with a joint on each face and the parts of a third joint on the face of the
/// first, above it.
fn frame() -> Fixture {
    let mut f = Fixture::new();
    f.ok(&owned(
        "define-material",
        &["--name", "FixtureSteel", "--density", "7850"],
    ));
    f.ok(&owned(
        "define-fastener",
        &["--fastener-library", SYNTHETIC, "--designation", WASHERED],
    ));
    let profile = |f: &Fixture, family: &str, shape: &[&str]| {
        let mut args = vec!["--family", family, "--r", "0"];
        args.extend_from_slice(shape);
        let profile = f.ok(&owned("define-profile", &args));
        text(at(&profile, &["definition"]), "digest")
    };
    let beam = profile(
        &f,
        "i_shape",
        &["--h", "180", "--b", "100", "--tw", "8", "--tf", "12"],
    );
    let column = profile(
        &f,
        "i_shape",
        &["--h", "300", "--b", "220", "--tw", "12", "--tf", "15"],
    );
    for (id, kind, start, end, pinned) in [
        (COLUMN, "column", "0,0,0", "0,0,1000", column.as_str()),
        (BEAM, "beam", "0,162,500", "0,1000,500", beam.as_str()),
        (BEAM2, "beam", "0,-162,500", "0,-1000,500", beam.as_str()),
        (BEAM4, "beam", "0,162,780", "0,1000,780", beam.as_str()),
    ] {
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
                pinned,
            ],
        ));
    }
    f.fork();
    f
}

/// One command line of a script, bound to the workspace store.
fn line(store: &str, command: &str) -> Json {
    Json::Array(
        command
            .split_whitespace()
            .chain(["--store", store])
            .map(Json::text)
            .collect(),
    )
}

/// The code of a refused command; the caller checks that the model did not move.
fn refused(f: &Fixture, args: &[String]) -> String {
    let (code, body) = f.run(args);
    assert_eq!(code, 2, "{} {args:?}: {body:?}", args[0]);
    text(&body, "code")
}

fn edit(target: &str, more: &[&str], op: &str) -> Vec<String> {
    let mut args = vec!["--target", target];
    args.extend_from_slice(more);
    args.extend_from_slice(&["--op-id", op]);
    owned("edit-rib", &args)
}

fn bind(name: &str, kind: &str, scope: &str, id: &str, op: &str) -> Vec<String> {
    owned(
        "record-create",
        &[
            "--name", name, "--kind", kind, "--scope", scope, "--new-id", id, "--op-id", op,
        ],
    )
}

fn triangle(length: f64, depth: f64) -> Vec<Vec<f64>> {
    vec![
        vec![0.0, 0.0, 0.0],
        vec![length, 0.0, 0.0],
        vec![0.0, depth, 0.0],
    ]
}

fn rectangle(length: f64, depth: f64) -> Vec<Vec<f64>> {
    vec![
        vec![0.0, 0.0, 0.0],
        vec![length, 0.0, 0.0],
        vec![length, depth, 0.0],
        vec![0.0, depth, 0.0],
    ]
}

/// The ribs an `edit-rib` reply lists: identity, shape and the two legs.
fn rows(reply: &Json) -> Vec<[String; 4]> {
    let mut rows: Vec<[String; 4]> = list(reply, "ribs")
        .iter()
        .map(|r| {
            [
                text(r, "id"),
                text(r, "shape"),
                text(r, "length_mm"),
                text(r, "depth_mm"),
            ]
        })
        .collect();
    rows.sort();
    rows
}

fn row(id: &str, shape: &str, length: &str, depth: &str) -> [String; 4] {
    [
        id.to_owned(),
        shape.to_owned(),
        length.to_owned(),
        depth.to_owned(),
    ]
}

fn identity(element: &Json) -> String {
    element
        .get(if element.get("element_id").is_ok() {
            "element_id"
        } else {
            "id"
        })
        .ok()
        .and_then(|id| id.string().ok())
        .unwrap()
        .to_owned()
}

/// The members, plates and welds of the head as the CLI lists them.
#[derive(Debug, PartialEq)]
struct Model {
    parts: Vec<Json>,
    welds: Vec<Json>,
}

impl Model {
    fn of(f: &Fixture) -> Self {
        let parts = f.ok(&owned("inspect-elements", &[]));
        let mut all = list(&parts, "members").to_vec();
        all.extend(list(&parts, "plates").to_vec());
        Self {
            parts: all,
            welds: list(&f.ok(&owned("welds", &[])), "welds").to_vec(),
        }
    }

    fn part(&self, id: &str) -> &Json {
        self.parts.iter().find(|p| identity(p) == id).unwrap()
    }

    /// One part or weld by identity.
    fn element(&self, id: &str) -> &Json {
        self.parts
            .iter()
            .chain(&self.welds)
            .find(|e| identity(e) == id)
            .unwrap()
    }

    /// The contours of the two haunches.
    fn contours(&self) -> [Vec<Vec<f64>>; 2] {
        [RIB, RIB2].map(|id| {
            list(self.part(id), "contour_points_mm")
                .iter()
                .map(|point| {
                    point
                        .array()
                        .unwrap()
                        .iter()
                        .map(|c| c.float().unwrap())
                        .collect()
                })
                .collect()
        })
    }

    /// The hole records of one part, by the group that generated each.
    fn holes(&self, id: &str) -> Vec<String> {
        let mut owners: Vec<String> = list(self.part(id), "hole_records")
            .iter()
            .map(|h| text(h, "generated_by"))
            .collect();
        owners.sort();
        owners
    }

    /// Everything that is no rib: the members with their holes, the other plates and welds.
    fn rest(&self) -> Vec<&Json> {
        self.parts
            .iter()
            .chain(&self.welds)
            .filter(|e| !DRIVEN.contains(&identity(e).as_str()))
            .collect()
    }
}

fn bound_frame() -> Fixture {
    let f = frame();
    let store = f.workspace.as_deref().unwrap();
    // Both joints, both haunches and the parts of the third joint land unbound in one revision,
    // then each end plate takes its haunch as a rib.
    let script = Json::Array(
        [
            format!("create-plate --name EP1 --material FixtureSteel --new-id {PLATE} --width 180 --length 300 --thickness 12 --plane -90,162,350,1,0,0,0,0,1 --op-id {OP}01"),
            format!("create-weld --name W1 --new-id {WELD} --main {BEAM} --secondary {PLATE} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id {OP}02"),
            format!("create-bolt-group --name BG1 --new-id {ROWS} --parts {COLUMN},{PLATE} --designation {WASHERED} --point1 0,162,350 --point2 0,162,650 --plane-normal 0,1,0 --offset-start 40 --count 2 --pitch 220 --row-spacings 130 --cut-depth 80 --op-id {OP}03"),
            // The haunch: a 650 x 300 triangle under the beam, 12 mm thick on the plane of the
            // web, its vertical leg against the end plate and its top leg on the bottom flange.
            format!("create-plate --name H1 --material FixtureSteel --new-id {RIB} --contour 0,0;650,0;0,300 --thickness 12 --plane 6,162,410,0,1,0,0,0,-1 --op-id {OP}04"),
            format!("create-weld --name HW1 --new-id {RIB_WELD} --main {BEAM} --secondary {RIB} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id {OP}05"),
            format!("create-plate --name EP2 --material FixtureSteel --new-id {PLATE2} --width 180 --length 300 --thickness 12 --plane -90,-150,350,1,0,0,0,0,1 --op-id {OP}06"),
            format!("create-weld --name W2 --new-id {WELD2} --main {BEAM2} --secondary {PLATE2} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id {OP}07"),
            format!("create-bolt-group --name BG2 --new-id {ROWS2} --parts {COLUMN},{PLATE2} --designation {WASHERED} --point1 0,-162,350 --point2 0,-162,650 --plane-normal 0,-1,0 --offset-start 40 --count 2 --pitch 220 --row-spacings 130 --cut-depth 80 --op-id {OP}08"),
            format!("create-plate --name H2 --material FixtureSteel --new-id {RIB2} --contour 0,0;650,0;0,300 --thickness 12 --plane -6,-162,410,0,-1,0,0,0,-1 --op-id {OP}09"),
            format!("create-weld --name HW2 --new-id {RIB_WELD2} --main {BEAM2} --secondary {RIB2} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id {OP}10"),
            // The parts of a joint on the face of the first and above it; they stay unbound.
            format!("create-plate --name EP4 --material FixtureSteel --new-id {PLATE4} --width 180 --length 160 --thickness 12 --plane -90,162,700,1,0,0,0,0,1 --op-id {OP}11"),
            format!("create-weld --name W4 --new-id {WELD4} --main {BEAM4} --secondary {PLATE4} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id {OP}12"),
            format!("create-bolt-group --name BG4 --new-id {ROWS4} --parts {COLUMN},{PLATE4} --designation {WASHERED} --point1 0,162,700 --point2 0,162,860 --plane-normal 0,1,0 --offset-start 40 --count 2 --pitch 80 --row-spacings 130 --cut-depth 80 --op-id {OP}13"),
            format!("record-create --name EP1 --kind end_plate_v1 --scope {COLUMN},{BEAM},{PLATE},{WELD},{ROWS} --new-id {OWNER} --op-id {OP}14"),
            format!("record-create --name H1 --kind rib_v1 --scope {OWNER},{RIB},{RIB_WELD} --new-id {RIB_RECORD} --op-id {OP}15"),
        ]
        .iter()
        .map(|command| line(store, command))
        .collect(),
    );
    let path = f.shared.root.join("ribs.json");
    fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let placed = f.ok(&owned(
        "run-script",
        &["--file", path.to_str().unwrap(), "--atomic-base", &base],
    ));
    assert_eq!(text(&placed, "outcome"), "batch_committed");
    assert_eq!(placed.get("commands").unwrap(), &Json::uint(15));

    // The second end plate of a column is the side opposite the first: the same face again is
    // refused, and nothing is written. (A face at right angles is told apart by the unit test
    // of `apart`; no such joint can be drilled into this column.)
    let head = f.head();
    let same_face = format!("{COLUMN},{BEAM4},{PLATE4},{WELD4},{ROWS4}");
    assert_eq!(
        refused(
            &f,
            &bind("EP4", "end_plate_v1", &same_face, OWNER4, &op(31))
        ),
        "INVALID_ARGUMENT"
    );
    assert_eq!(f.head(), head);
    let far_face = format!("{COLUMN},{BEAM2},{PLATE2},{WELD2},{ROWS2}");
    f.ok(&bind("EP2", "end_plate_v1", &far_face, OWNER2, &op(21)));
    let haunch = format!("{OWNER2},{RIB2},{RIB_WELD2}");
    f.ok(&bind("H2", "rib_v1", &haunch, RIB_RECORD2, &op(22)));

    f
}

#[test]
fn catalog_edit_is_pinned_to_one_rib_and_reopens_through_the_cli() {
    use beamcraft_commands::worker::{EndPlateQuery, RibEdit, edit_rib_at, end_plates_at};
    use beamcraft_host::control::{Cancellation, Control};
    use beamcraft_model::{ErrorCode, digest::ContentDigest, id::ElementId};
    use std::path::{Path, PathBuf};

    let f = bound_frame();
    let store = PathBuf::from(f.workspace.as_deref().unwrap());
    let worker = Path::new(env!("CARGO_BIN_EXE_beamcraft")).with_file_name(format!(
        "beamcraft-usd-worker{}",
        std::env::consts::EXE_SUFFIX
    ));
    let control = || Control::new(None, Cancellation::default()).unwrap();
    let pin = || {
        text(&f.ok(&owned("open-revision", &[])), "manifest_digest")
            .parse::<ContentDigest>()
            .unwrap()
    };
    let owner = ElementId::parse(OWNER).unwrap();
    let read = || {
        end_plates_at(
            &worker,
            store.clone(),
            pin(),
            EndPlateQuery::Owner(owner),
            &control(),
        )
        .unwrap()
        .pop()
        .unwrap()
        .rib
        .unwrap()
    };
    let shown = pin();
    let rib = read();
    assert_eq!(rib.id, ElementId::parse(RIB_RECORD).unwrap());
    assert_eq!((rib.length_mm, rib.depth_mm), (650., 300.));
    let before = Model::of(&f);
    let apply = |target, length| {
        edit_rib_at(
            &worker,
            RibEdit {
                store: store.clone(),
                actor: None,
                manifest: shown,
                owner,
                rib: target,
                length_mm: Some(length),
                depth_mm: None,
            },
            &control(),
        )
    };
    for (target, length) in [(rib.id, -1.), (ElementId::parse(RIB_RECORD2).unwrap(), 800.)] {
        assert_eq!(apply(target, length).unwrap_err().code, ErrorCode::InvalidArgument);
        assert_eq!(pin(), shown);
    }
    let change = apply(rib.id, 800.).unwrap();
    assert_eq!(change.id, owner);
    assert_eq!(change.revision.id, f.head());
    let edited = Model::of(&f);
    assert_eq!(edited.contours(), [triangle(800., 300.), triangle(650., 300.)]);
    assert_eq!(edited.rest(), before.rest());
    assert_ne!(edited.element(RIB_WELD), before.element(RIB_WELD));
    assert_eq!(edited.element(RIB_WELD2), before.element(RIB_WELD2));
    assert_eq!(read().length_mm, 800.);
    assert_eq!(apply(rib.id, 700.).unwrap_err().code, ErrorCode::BaseRevisionMismatch);
    assert_eq!(change.revision.id, f.head());
    f.undo();
    assert_eq!(Model::of(&f), before);
    assert_eq!(read().length_mm, 650.);
}

#[test]
fn a_rib_follows_its_owner_and_both_sides_of_a_joint_follow_one_edit() {
    let f = bound_frame();
    // Ownership is explicit: each rib names its end plate, its plate and its weld.
    let listed = list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    assert_eq!(listed.len(), 4);
    let record = |kind: &str, key: &str, id: &str| {
        listed
            .iter()
            .find(|r| text(r, "kind") == kind && text(r, key) == id)
            .cloned()
            .unwrap()
    };
    for (owner, rib, plate, weld, group) in [
        (OWNER, RIB_RECORD, RIB, RIB_WELD, ROWS),
        (OWNER2, RIB_RECORD2, RIB2, RIB_WELD2, ROWS2),
    ] {
        let bound = record("rib_v1", "owner", owner);
        assert_eq!(text(&bound, "id"), rib);
        assert_eq!(text(&bound, "plate"), plate);
        assert_eq!(text(&bound, "weld"), weld);
        assert_eq!(
            text(&record("end_plate_v1", "bolt_group", group), "id"),
            owner
        );
    }

    let untouched = Model::of(&f);
    assert_eq!(
        untouched.contours(),
        [triangle(650.0, 300.0), triangle(650.0, 300.0)]
    );
    let column_holes = untouched.holes(COLUMN);
    assert_eq!(column_holes.len(), 12);
    let head = f.head();
    // The column hosts its two sides: the joint on the same face as the first stays unbound.
    assert_eq!(
        refused(
            &f,
            &bind("EP4", "end_plate_v1", &same_face, OWNER4, &op(31))
        ),
        "INVALID_ARGUMENT"
    );
    // A rib is not the end plate itself, and an end plate owns one rib.
    let own_plate = format!("{OWNER},{PLATE},{WELD}");
    assert_eq!(
        refused(&f, &bind("EP", "rib_v1", &own_plate, OTHER, &op(19))),
        "INVALID_ARGUMENT"
    );
    let twice = format!("{OWNER},{RIB},{RIB_WELD}");
    assert_eq!(
        refused(&f, &bind("H1", "rib_v1", &twice, OTHER, &op(19))),
        "DEPENDENCY_CONFLICT"
    );
    // Nothing but the owner record writes a rib: no direct edit, no delete.
    for args in [
        owned("update-element", &["--id", RIB, "--thickness", "15"]),
        owned(
            "move-plate-edge",
            &["--id", RIB, "--edge", "0", "--delta", "10,0"],
        ),
        owned(
            "update-element",
            &["--id", RIB2, "--contour", "0,0;700,0;0,300"],
        ),
        owned("delete-element", &["--id", RIB]),
        owned("delete-element", &["--id", RIB_WELD2]),
        owned("delete-element", &["--id", RIB_RECORD]),
    ] {
        assert_eq!(refused(&f, &args), "DEPENDENCY_CONFLICT", "{}", args[0]);
    }
    // The typed refusals of the edit itself.
    for args in [
        edit(RIB_RECORD, &[], &op(31)),
        edit(RIB_RECORD, &["--length", "0"], &op(31)),
        edit(RIB_RECORD, &["--depth", "nan"], &op(31)),
        edit(RIB_RECORD, &["--shape", "haunch"], &op(31)),
        edit(RIB_RECORD, &["--length", "650"], &op(31)),
    ] {
        assert_eq!(refused(&f, &args), "INVALID_ARGUMENT", "{args:?}");
    }
    assert_eq!(
        refused(&f, &edit(PLATE, &["--length", "700"], &op(31))),
        "NOT_FOUND"
    );
    assert_eq!(f.head(), head);
    assert_eq!(Model::of(&f), untouched);

    // One owner edit: the contour of the rib alone, its weld with it, in one revision.
    let reply = f.ok(&edit(
        RIB_RECORD,
        &["--length", "800", "--depth", "400"],
        &op(41),
    ));
    assert_eq!(text(&reply, "outcome"), "rib_committed");
    assert_eq!(text(&reply, "element_id"), RIB_RECORD);
    assert_eq!(
        rows(&reply),
        [
            row(RIB_RECORD, "triangle", "800", "400"),
            row(RIB_RECORD2, "triangle", "650", "300")
        ]
    );
    let edited = Model::of(&f);
    assert_eq!(
        edited.contours(),
        [triangle(800.0, 400.0), triangle(650.0, 300.0)]
    );
    assert_eq!(edited.rest(), untouched.rest());
    // The weld follows its line: the edited haunch's grew, the other did not move.
    assert_ne!(
        text(edited.element(RIB_WELD), "length_mm"),
        text(edited.element(RIB_WELD2), "length_mm")
    );
    assert_eq!(
        text(edited.element(RIB_WELD2), "length_mm"),
        text(untouched.element(RIB_WELD2), "length_mm")
    );
    // A new outline keeps the legs. The weld lines run along the sides of the plate, so they
    // move with the outline; nothing outside the edited rib is written.
    let reply = f.ok(&edit(RIB_RECORD, &["--shape", "rectangle"], &op(42)));
    assert_eq!(text(&reply, "outcome"), "rib_committed");
    assert_eq!(text(at(&reply, &["revision"]), "revision_id"), f.head());
    assert_eq!(
        rows(&reply),
        [
            row(RIB_RECORD, "rectangle", "800", "400"),
            row(RIB_RECORD2, "triangle", "650", "300")
        ]
    );
    let squared = Model::of(&f);
    assert_eq!(
        squared.contours(),
        [rectangle(800.0, 400.0), triangle(650.0, 300.0)]
    );
    assert_eq!(squared.element(RIB_WELD2), edited.element(RIB_WELD2));
    assert_ne!(squared.element(RIB_WELD), edited.element(RIB_WELD));
    assert_eq!(squared.rest(), untouched.rest());
    // A retry of the accepted operation replays; the same identity with another content refuses.
    let head = f.head();
    assert_eq!(
        text(
            &f.ok(&edit(RIB_RECORD, &["--shape", "rectangle"], &op(42))),
            "outcome"
        ),
        "rib_replayed"
    );
    assert_eq!(
        refused(&f, &edit(RIB_RECORD, &["--depth", "450"], &op(42))),
        "OP_ID_REUSE"
    );
    assert_eq!(f.head(), head);
    // One undo unit: the shape returns with the legs it had.
    f.undo();
    assert_eq!(Model::of(&f), edited);
    f.redo();
    assert_eq!(Model::of(&f), squared);

    // The two end plates of the column are declared the two sides of one joint.
    let pair = format!("{OWNER},{OWNER2}");
    f.ok(&bind("J1", "end_plate_sides_v1", &pair, SIDES, &op(51)));
    let listed = list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    let sides = listed
        .iter()
        .find(|r| text(r, "kind") == "end_plate_sides_v1")
        .unwrap();
    assert_eq!(text(sides, "id"), SIDES);
    assert_eq!(text(sides, "first"), OWNER);
    assert_eq!(text(sides, "second"), OWNER2);
    assert_eq!(listed.len(), 5);
    let head = f.head();
    let same = format!("{OWNER},{OWNER}");
    assert_eq!(
        refused(&f, &bind("J0", "end_plate_sides_v1", &same, OTHER, &op(52))),
        "INVALID_ARGUMENT"
    );
    let again = format!("{OWNER2},{OWNER}");
    assert_eq!(
        refused(
            &f,
            &bind("J2", "end_plate_sides_v1", &again, OTHER, &op(52))
        ),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(
        refused(&f, &owned("delete-element", &["--id", SIDES])),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(f.head(), head);

    // The first rib would change but the second rejects an unchanged leg. Neither
    // side, the welds, nor the revision may be written on this refused edit.
    let before_refusal = Model::of(&f);
    assert_eq!(
        refused(&f, &edit(SIDES, &["--length", "650"], &op(55))),
        "INVALID_ARGUMENT"
    );
    assert_eq!(f.head(), head);
    assert_eq!(Model::of(&f), before_refusal);

    // Pull one side, both follow: each rib takes the named leg in the same revision, and keeps
    // the legs and the outline the request does not name.
    let head_before = f.head();
    let reply = f.ok(&edit(SIDES, &["--length", "750"], &op(53)));
    assert_eq!(text(&reply, "outcome"), "rib_committed");
    assert_eq!(text(&reply, "element_id"), SIDES);
    assert_eq!(
        rows(&reply),
        [
            row(RIB_RECORD, "rectangle", "750", "400"),
            row(RIB_RECORD2, "triangle", "750", "300")
        ]
    );
    assert_eq!(text(at(&reply, &["revision"]), "revision_id"), f.head());
    assert_ne!(f.head(), head_before);
    let both = Model::of(&f);
    assert_eq!(
        both.contours(),
        [rectangle(750.0, 400.0), triangle(750.0, 300.0)]
    );
    f.ok(&edit(SIDES, &["--depth", "450"], &op(54)));
    assert_eq!(
        Model::of(&f).contours(),
        [rectangle(750.0, 450.0), triangle(750.0, 450.0)]
    );
    assert_eq!(Model::of(&f).rest(), untouched.rest());
    // One undo unit returns both sides.
    f.undo();
    assert_eq!(Model::of(&f), both);
    f.redo();
    assert_eq!(
        Model::of(&f).contours(),
        [rectangle(750.0, 450.0), triangle(750.0, 450.0)]
    );

    // The layout edit of one side still works beside the ribs and keeps the other side whole.
    let before = Model::of(&f);
    f.ok(&owned(
        "update-bolt-group",
        &[
            "--target",
            OWNER2,
            "--spacings",
            "220",
            "--row-spacings",
            "140",
            "--op-id",
            &op(61),
        ],
    ));
    let after = Model::of(&f);
    assert_eq!(after.contours(), before.contours());
    // The first side keeps its plate, its beam and both haunch welds; the column keeps every
    // hole by its owner.
    for id in [PLATE, BEAM, RIB_WELD, RIB_WELD2] {
        assert_eq!(after.element(id), before.element(id), "{id}");
    }
    assert_eq!(after.holes(COLUMN), column_holes);

    // An approved numbering freezes the joint, the ribs with it: a fresh edit refuses and the
    // accepted one still replays.
    let frozen = f.head();
    let token = text(&f.ok(&owned("preview-numbering", &[])), "preview_token");
    f.ok(&owned(
        "approve-numbering",
        &["--preview-token", &token, "--op-id", &op(71)],
    ));
    let approved = f.head();
    assert_ne!(approved, frozen);
    assert_eq!(
        refused(&f, &edit(SIDES, &["--depth", "500"], &op(72))),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(f.head(), approved);
    let frozen_model = Model::of(&f);
    let replay = f.ok(&edit(SIDES, &["--depth", "450"], &op(54)));
    assert_eq!(text(&replay, "outcome"), "rib_replayed");
    assert_eq!(
        rows(&replay),
        [
            row(RIB_RECORD, "rectangle", "750", "450"),
            row(RIB_RECORD2, "triangle", "750", "450")
        ]
    );
    assert_eq!(f.head(), approved);
    assert_eq!(Model::of(&f), frozen_model);
}

#[test]
fn a_rib_binding_refuses_a_plate_with_a_shared_definition() {
    let f = frame();
    let store = f.workspace.as_deref().unwrap();
    // The existing first joint and its workshop haunch, without a rib binding yet.
    let script = Json::Array([
        format!("create-plate --name EP1 --material FixtureSteel --new-id {PLATE} --width 180 --length 300 --thickness 12 --plane -90,162,350,1,0,0,0,0,1 --op-id {OP}01"),
        format!("create-weld --name W1 --new-id {WELD} --main {BEAM} --secondary {PLATE} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id {OP}02"),
        format!("create-bolt-group --name BG1 --new-id {ROWS} --parts {COLUMN},{PLATE} --designation {WASHERED} --point1 0,162,350 --point2 0,162,650 --plane-normal 0,1,0 --offset-start 40 --count 2 --pitch 220 --row-spacings 130 --cut-depth 80 --op-id {OP}03"),
        format!("create-plate --name H1 --material FixtureSteel --new-id {RIB} --contour 0,0;650,0;0,300 --thickness 12 --plane 6,162,410,0,1,0,0,0,-1 --op-id {OP}04"),
        format!("create-weld --name HW1 --new-id {RIB_WELD} --main {BEAM} --secondary {RIB} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id {OP}05"),
        format!("record-create --name EP1 --kind end_plate_v1 --scope {COLUMN},{BEAM},{PLATE},{WELD},{ROWS} --new-id {OWNER} --op-id {OP}14"),
    ].iter().map(|command| line(store, command)).collect());
    let path = f.shared.root.join("rib-shared-definition.json");
    fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    assert_eq!(
        text(
            &f.ok(&owned(
                "run-script",
                &["--file", path.to_str().unwrap(), "--atomic-base", &base]
            )),
            "outcome"
        ),
        "batch_committed"
    );
    let instance = "019a7bf0-0000-7000-8000-000000966410";
    f.ok(&owned(
        "copy-instance",
        &[
            "--id",
            RIB,
            "--new-id",
            instance,
            "--offset",
            "1000,0,0",
            "--op-id",
            &op(16),
        ],
    ));
    let scope = format!("{OWNER},{RIB},{RIB_WELD}");
    let binding = bind("H1", "rib_v1", &scope, RIB_RECORD, &op(17));
    let before = f.ok(&owned("record-list", &[]));
    assert_eq!(f.rejected(&binding), "DEPENDENCY_CONFLICT");
    assert_eq!(f.ok(&owned("record-list", &[])), before);
    // Removing only the copy leaves a valid, editable rib; no new binding restriction otherwise.
    f.ok(&owned(
        "delete-element",
        &["--id", instance, "--op-id", &op(18)],
    ));
    assert_eq!(text(&f.ok(&binding), "outcome"), "record_created");
    assert_eq!(
        text(
            &f.ok(&edit(RIB_RECORD, &["--length", "600"], &op(19))),
            "outcome"
        ),
        "rib_committed"
    );
}
