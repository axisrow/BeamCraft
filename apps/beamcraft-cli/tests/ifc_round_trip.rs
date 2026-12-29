// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic members over the shipped catalogues, MPL-2.0.

//! The export round trip of issue 857 through the real CLI binary. `export-ifc` writes the
//! section of every straight member as a swept solid beside its tessellation, in the kernel's
//! own member frame, and `import-ifc` brings the members of that file back into a new project:
//! the same count, the same catalogue profiles by designation, the same world axis, the roll
//! kept inside the placement. What the round trip does not carry is listed on both sides,
//! never silent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{self, StoreFixture, at, list, text};
use beamcraft_commands::definition::DefinitionRecord;
use beamcraft_commands::plate::inspect;
use beamcraft_engine::solid::rotate_vector;
use beamcraft_host::{revision::RevisionStore, storage::BlobStore};
use beamcraft_ifc::{members, verify};
use beamcraft_json::Json;
use std::fs;
use std::path::Path;
use std::process::Command;
use steel::engine::member::{ProfileInfo, straight_chord};

const ACTOR: &str = "019a7bf0-0000-7000-8000-0000000000a1";
const RUSSIA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/russia/environment.usda"
);
const EUROPE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/europe/environment.usda"
);

/// Runs the CLI with `args`, with no store prefix: the command names its own store or
/// destination. The configuration directory is the process's fresh empty one, so no spawn
/// reads the user's real application data.
fn spawn(args: &[&str]) -> (i32, Json) {
    let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .args(args)
        .env("BEAMCRAFT_CONFIG_DIR", support::process_config_dir())
        .output()
        .unwrap();
    let body = beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    (output.status.code().unwrap(), body)
}

fn ok(args: &[&str]) -> Json {
    let (code, body) = spawn(args);
    assert_eq!(code, 0, "{args:?}: {body:?}");
    body
}

/// The text of a JSON number at `path`.
fn number(json: &Json, path: &[&str]) -> String {
    match at(json, path) {
        Json::Number(value) => value.clone(),
        other => panic!("a number at {path:?}: {other:?}"),
    }
}

/// A project created with an environment of the shipped packs, as a user creates it.
struct Project {
    fixture: StoreFixture,
    store: String,
}

impl Project {
    fn with_environment(suite: &str, environment: &str) -> Self {
        let fixture = StoreFixture::new(suite);
        let config = fixture.root.join("config");
        let parent = fixture.root.join("models");
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&parent).unwrap();
        let created = ok(&[
            "create-project",
            "--parent",
            parent.to_str().unwrap(),
            "--name",
            "Source",
            "--actor-id",
            ACTOR,
            "--config-dir",
            config.to_str().unwrap(),
            "--environment",
            environment,
        ]);
        let store = text(at(&created, &["project"]), "path");
        Self { fixture, store }
    }

    fn path(&self, name: &str) -> String {
        self.fixture.root.join(name).to_str().unwrap().to_owned()
    }
}

/// A straight member of `store` over a catalogue designation, placed by its axis; `extra`
/// adds the roll, the kind or the section placement.
fn member(
    store: &str,
    name: &str,
    designation: &str,
    start: &str,
    end: &str,
    extra: &[&str],
) -> String {
    let mut args = vec![
        "create-member",
        "--store",
        store,
        "--name",
        name,
        "--profile",
        designation,
        "--start",
        start,
        "--end",
        end,
    ];
    args.extend_from_slice(extra);
    text(at(&ok(&args), &["member"]), "element_id")
}

/// Exports `store` to `file`: the report, and the written file checked by the structural
/// reader of the crate.
fn export(store: &str, file: &str) -> (Json, verify::StepFile) {
    let report = ok(&["export-ifc", "--store", store, "--out", file]);
    let written = verify::parse(&fs::read(file).unwrap()).unwrap();
    written.check().unwrap();
    (report, written)
}

fn row<'a>(report: &'a Json, element_id: &str) -> &'a Json {
    list(report, "elements")
        .iter()
        .find(|e| text(e, "element_id") == element_id)
        .unwrap()
}

fn has_finding(report: &Json, code: &str, element_id: &str) -> bool {
    list(report, "findings")
        .iter()
        .any(|f| text(f, "code") == code && at(f, &["element_id"]).string() == Ok(element_id))
}

fn omits(report: &Json, element_id: &str, what: &str) -> bool {
    list(row(report, element_id), "omissions")
        .iter()
        .any(|o| o.string() == Ok(what))
}

/// Imports `file` into the new project `name` under `root`, with the catalogue of the
/// environment file when there is one.
fn import(file: &str, root: &Path, name: &str, environment: Option<&str>) -> Json {
    let mut args = vec![
        "import-ifc",
        "--source",
        file,
        "--parent",
        root.to_str().unwrap(),
        "--name",
        name,
    ];
    if let Some(environment) = environment {
        args.extend(["--environment", environment]);
    }
    ok(&args)
}

/// The members `inspect-elements` reports, in element order.
fn inspected(store: &str) -> Vec<Json> {
    let (_, body) = StoreFixture::run_in(store, "inspect-elements", &[]);
    list(&body, "members").to_vec()
}

fn triple(json: &Json) -> [f64; 3] {
    let values: Vec<f64> = json
        .array()
        .unwrap()
        .iter()
        .map(|v| v.float().unwrap())
        .collect();
    [values[0], values[1], values[2]]
}

/// The world axis of a member as `inspect-elements` reports it: the local axis points placed
/// by the element's rigid placement.
fn world_axis(record: &Json) -> [[f64; 3]; 2] {
    let quaternion: Vec<f64> = at(record, &["placement", "orientation_xyzw"])
        .array()
        .unwrap()
        .iter()
        .map(|v| v.float().unwrap())
        .collect();
    let [x, y, z, w] = [quaternion[0], quaternion[1], quaternion[2], quaternion[3]];
    let translation = triple(at(record, &["placement", "translation_mm"]));
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let mut axis = [[0.0; 3]; 2];
    for (slot, point) in axis.iter_mut().zip(list(record, "axis_points_mm")) {
        let v = triple(point);
        let u = cross([x, y, z], v).map(|c| 2.0 * c);
        let c = cross([x, y, z], u);
        *slot = core::array::from_fn(|i| v[i] + w * u[i] + c[i] + translation[i]);
    }
    axis
}

/// The world axis of a member as the import reply reports it.
fn reply_axis(member: &Json) -> [[f64; 3]; 2] {
    let mut axis = [[0.0; 3]; 2];
    for (slot, point) in axis.iter_mut().zip(list(member, "axis_world_mm")) {
        *slot = triple(point);
    }
    axis
}

/// Whether two axes name the same line to a micrometre.
fn same_axis(a: [[f64; 3]; 2], b: [[f64; 3]; 2]) -> bool {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .all(|(p, q)| (p - q).abs() < 1e-6)
}

/// The section frames a file carries, by member name: where each member's section sits and
/// how it is turned in the world, as the crate's reader composes it from the file.
fn frames_of(path: &str) -> Vec<(String, [[f64; 3]; 4])> {
    members::read(&fs::read(path).unwrap())
        .unwrap()
        .members
        .into_iter()
        .map(|m| {
            let frame = m.placement;
            (
                m.name.unwrap_or_default(),
                [frame.origin_mm, frame.x, frame.y, frame.z],
            )
        })
        .collect()
}

fn same_frame(a: &[[f64; 3]; 4], b: &[[f64; 3]; 4]) -> bool {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .all(|(p, q)| (p - q).abs() < 1e-6)
}

#[test]
fn a_store_of_catalogue_members_round_trips_member_for_member() {
    // Eight straight members over four families of the `russia` catalogue (an I-shape, a
    // tapered I, a tapered channel and a square hollow) and a rectangle: horizontal, vertical,
    // sloped, along +Y and along -X, two of them rolled.
    let p = Project::with_environment("ifc-round-trip", "russia");
    let rectangle = text(
        at(
            &ok(&[
                "define-profile",
                "--store",
                &p.store,
                "--width",
                "120",
                "--height",
                "60",
            ]),
            &["definition"],
        ),
        "digest",
    );
    member(&p.store, "B1", "35B1", "0,0,0", "6000,0,0", &[]);
    member(
        &p.store,
        "C1",
        "35B1",
        "8000,0,0",
        "8000,0,4000",
        &["--kind", "column"],
    );
    member(&p.store, "B2", "I20", "10000,0,0", "16000,0,4000", &[]);
    member(
        &p.store,
        "B3",
        "C20",
        "0,3000,0",
        "6000,3000,0",
        &["--roll", "0.5"],
    );
    member(&p.store, "B4", "100x100x4", "0,6000,0", "0,11000,0", &[]);
    member(
        &p.store,
        "C2",
        "I20",
        "20000,0,0",
        "20000,0,3000",
        &["--kind", "column", "--roll", "1"],
    );
    ok(&[
        "create-member",
        "--store",
        &p.store,
        "--name",
        "B5",
        "--profile-digest",
        &rectangle,
        "--start",
        "0,9000,0",
        "--end",
        "5000,9000,0",
    ]);
    member(&p.store, "B6", "C20", "9000,12000,0", "3000,12000,0", &[]);
    let source = inspected(&p.store);
    assert_eq!(source.len(), 8);

    // The file carries every member's section beside its body: one definition per distinct
    // profile, five over the four catalogue families and the rectangle.
    let file = p.path("source.ifc");
    let (report, written) = export(&p.store, &file);
    for record in &source {
        let element_id = text(record, "element_id");
        assert_eq!(
            text(row(&report, &element_id), "representation"),
            "Tessellation+SweptSolid",
            "{element_id}"
        );
        assert!(!omits(&report, &element_id, "fabrication"));
    }
    let counts = &written.check().unwrap().counts;
    let count = |name: &str| counts.get(name).copied().unwrap_or(0);
    assert_eq!(count("IFCEXTRUDEDAREASOLID"), 8);
    assert_eq!(count("IFCISHAPEPROFILEDEF"), 1);
    assert_eq!(count("IFCRECTANGLEPROFILEDEF"), 1);
    assert_eq!(count("IFCSHAPEREPRESENTATION"), 16);
    assert_eq!(
        count("IFCARBITRARYCLOSEDPROFILEDEF") + count("IFCARBITRARYPROFILEDEFWITHVOIDS"),
        3,
        "the tapered I, the channel and the hollow are outlines"
    );

    // The export writes the kernel's own frame, the roll included. For every member of the
    // source store, the frame `straight_chord` builds, moved as the element's placement moves
    // it, is the frame the file carries: an export that lost the roll would write another.
    let blobs = BlobStore::new(&p.store).unwrap();
    let opened = inspect(&RevisionStore::new(blobs)).unwrap();
    let written = frames_of(&file);
    assert_eq!(written.len(), source.len());
    for record in &opened.members {
        let authored = &record.authored;
        let profile = match &opened.definitions[&authored.profile] {
            DefinitionRecord::RectangleProfile {
                width_mm,
                height_mm,
                section,
            } => ProfileInfo::Rectangle {
                width_mm: *width_mm,
                height_mm: *height_mm,
                declared_area_mm2: section.area_mm2,
            },
            DefinitionRecord::SectionProfile { shape, section } => ProfileInfo::Section {
                shape: shape.clone(),
                declared_area_mm2: section.area_mm2,
            },
            other => panic!("a member pins a profile, got {other:?}"),
        };
        let chord = straight_chord(authored, &profile).unwrap().unwrap();
        let turn = |v: [f64; 3]| rotate_vector(v, authored.placement.orientation_xyzw);
        let mut kernel = [chord.start_mm, chord.axes[0], chord.axes[1], chord.axes[2]].map(turn);
        for (origin, shift) in kernel[0].iter_mut().zip(authored.placement.translation_mm) {
            *origin += shift;
        }
        let (_, in_file) = written
            .iter()
            .find(|(name, _)| *name == authored.name)
            .unwrap();
        assert!(
            same_frame(&kernel, in_file),
            "{}: {kernel:?} against {in_file:?}",
            authored.name
        );
    }

    // The import brings the eight members back: every catalogue profile by designation, the
    // rectangle by its dimensions, and the axis of each member where it was, to a micrometre.
    let imported = import(&file, &p.fixture.root, "imported", Some(RUSSIA));
    assert_eq!(number(&imported, &["counts", "imported"]), "8");
    assert_eq!(number(&imported, &["counts", "skipped"]), "0");
    assert_eq!(number(&imported, &["counts", "profiles_published"]), "5");
    assert_eq!(list(&imported, "losses").len(), 0, "{imported:?}");
    let back = list(&imported, "members");
    assert_eq!(back.len(), 8);
    for (original, member) in source.iter().zip(back) {
        assert_eq!(text(member, "name"), text(original, "name"));
        assert!(
            same_axis(world_axis(original), reply_axis(member)),
            "{}: {:?} against {:?}",
            text(member, "name"),
            reply_axis(member),
            world_axis(original)
        );
        let from_catalogue = at(member, &["profile_from_catalogue"]).boolean().unwrap();
        assert_eq!(from_catalogue, text(member, "name") != "B5");
    }

    // The imported store holds them as any created member, each on its axis.
    let imported_store = p.fixture.root.join("imported");
    let reopened = inspected(imported_store.to_str().unwrap());
    assert_eq!(reopened.len(), 8);
    for (original, member) in source.iter().zip(&reopened) {
        assert_eq!(text(member, "kind"), text(original, "kind"));
        assert!(same_axis(world_axis(original), world_axis(member)));
    }

    // Materials are not carried yet (slice 3): like the source members, the imported ones have
    // none, so both stores check the same, red by `PART_WITHOUT_MATERIAL` and by nothing else.
    let counts_of = |store: &str| {
        let (code, checked) = spawn(&["check-model", "--store", store]);
        assert_eq!(text(&checked, "status"), "red", "{checked:?}");
        assert_ne!(code, 0);
        at(&checked, &["counts"]).clone()
    };
    let source_counts = counts_of(&p.store);
    assert_eq!(counts_of(imported_store.to_str().unwrap()), source_counts);
    assert_eq!(
        number(&source_counts, &["PART_WITHOUT_MATERIAL", "fail"]),
        "8"
    );

    // The import keeps that frame: a second export of the imported store carries the same.
    let again = p.path("again.ifc");
    export(imported_store.to_str().unwrap(), &again);
    let before = frames_of(&file);
    let after = frames_of(&again);
    assert_eq!(after.len(), 8);
    for ((name, before), (_, after)) in before.iter().zip(&after) {
        assert!(
            same_frame(before, after),
            "{name}: {before:?} against {after:?}"
        );
    }
}

#[test]
fn a_hollow_section_and_a_channel_of_the_europe_catalogue_come_back() {
    // The parametric circular hollow and the parallel-flange channel are in the `europe` pack.
    let p = Project::with_environment("ifc-round-trip-europe", "europe");
    member(
        &p.store,
        "H1",
        "CHS42.4x3.0",
        "0,0,0",
        "4000,0,0",
        &["--roll", "0.25"],
    );
    member(&p.store, "U1", "UPE120", "6000,0,0", "6000,3000,5000", &[]);
    let source = inspected(&p.store);
    assert_eq!(source.len(), 2);
    let file = p.path("europe.ifc");
    let (_, written) = export(&p.store, &file);
    let counts = &written.check().unwrap().counts;
    assert_eq!(counts.get("IFCCIRCLEHOLLOWPROFILEDEF"), Some(&1));
    assert_eq!(counts.get("IFCARBITRARYCLOSEDPROFILEDEF"), Some(&1));
    let imported = import(&file, &p.fixture.root, "imported", Some(EUROPE));
    assert_eq!(number(&imported, &["counts", "imported"]), "2");
    assert_eq!(list(&imported, "losses").len(), 0, "{imported:?}");
    let back = list(&imported, "members");
    for (original, member) in source.iter().zip(back) {
        assert!(at(member, &["profile_from_catalogue"]).boolean().unwrap());
        assert!(same_axis(world_axis(original), reply_axis(member)));
    }
    assert_eq!(
        back.iter()
            .map(|m| text(m, "designation"))
            .collect::<Vec<_>>(),
        ["CHS42.4x3.0", "UPE120"]
    );
}

#[test]
fn what_the_round_trip_does_not_carry_is_listed_on_both_sides() {
    // A cut member, a member whose section is placed off its axis, and a curved beam.
    let f = StoreFixture::new("ifc-round-trip-losses");
    let store = f.root.join("store");
    let store = store.to_str().unwrap();
    let run = |command: &str, extra: &[&str]| -> Json {
        let (code, body) = f.run(command, extra);
        assert_eq!(code, 0, "{command} {extra:?}: {body:?}");
        body
    };
    let rectangle = text(
        at(
            &run("define-profile", &["--width", "100", "--height", "50"]),
            &["definition"],
        ),
        "digest",
    );
    let by_dimensions = |name: &str, start: &str, end: &str, extra: &[&str]| {
        let mut args = vec![
            "--profile-digest",
            &rectangle,
            "--name",
            name,
            "--start",
            start,
            "--end",
            end,
        ];
        args.extend_from_slice(extra);
        text(at(&run("create-member", &args), &["member"]), "element_id")
    };
    let cut = by_dimensions("cut", "0,0,0", "6000,0,0", &[]);
    let placed = by_dimensions(
        "placed",
        "0,2000,0",
        "6000,2000,0",
        &["--section-plane", "left"],
    );
    let arc = text(
        at(
            &run(
                "create-curved-beam",
                &[
                    "--points",
                    "1000,4000,0;0,5000,0;-1000,4000,0",
                    "--profile-digest",
                    &rectangle,
                    "--name",
                    "arc",
                ],
            ),
            &["member"],
        ),
        "element_id",
    );
    run(
        "cut-by-plane",
        &[
            "--id",
            &cut,
            "--operation-id",
            "019a7bf0-0000-7000-8000-0000000000c4",
            "--point",
            "3000,0,0",
            "--normal",
            "1,0,0",
            "--keep",
            "positive",
        ],
    );

    // The export: the cut member's solid is its section over the whole axis and says so; the
    // placed member and the curved beam get no solid, keep their bodies and are listed.
    let file = f.root.join("losses.ifc");
    let file = file.to_str().unwrap();
    let (report, written) = export(store, file);
    assert_eq!(
        text(row(&report, &cut), "representation"),
        "Tessellation+SweptSolid"
    );
    assert!(omits(&report, &cut, "fabrication"));
    assert!(!has_finding(&report, "IFC_SECTION_OMITTED", &cut));
    for without in [&placed, &arc] {
        assert_eq!(
            text(row(&report, without), "representation"),
            "Tessellation"
        );
        assert!(has_finding(&report, "IFC_SECTION_OMITTED", without));
    }
    let counts = &written.check().unwrap().counts;
    assert_eq!(counts.get("IFCEXTRUDEDAREASOLID"), Some(&1));

    // The import: the cut member returns uncut; the placed member and the curved beam are
    // listed losses.
    let imported = import(file, &f.root, "imported", None);
    assert_eq!(number(&imported, &["counts", "imported"]), "1");
    assert_eq!(number(&imported, &["counts", "skipped"]), "2");
    assert!(
        list(&imported, "losses")
            .iter()
            .any(|l| text(l, "code") == "MEMBER_REPRESENTATION_NOT_SWEPT"),
        "{imported:?}"
    );
    let back = list(&imported, "members");
    assert_eq!(back.len(), 1);
    assert_eq!(text(&back[0], "name"), "cut");
    let reopened = inspected(f.root.join("imported").to_str().unwrap());
    assert_eq!(reopened.len(), 1);
    assert!(at(&reopened[0], &["cuts"]).array().unwrap().is_empty());
    assert!(same_axis(
        reply_axis(&back[0]),
        [[0.0, 0.0, 0.0], [6000.0, 0.0, 0.0]]
    ));
}

#[test]
fn a_mixed_delivery_reports_the_plate_member_hole_and_material() {
    let p = Project::with_environment("ifc-mixed-losses", "russia");
    let run = |command: &str, args: &[&str]| {
        let (code, body) = StoreFixture::run_in(&p.store, command, args);
        assert_eq!(code, 0, "{command}: {body:?}");
        body
    };
    let material = run("define-material", &["--density", "7850", "--grade", "S355"]);
    let digest = text(at(&material, &["definition"]), "digest");
    let rectangle = run("define-profile", &["--width", "200", "--height", "300"]);
    let beam = run(
        "create-member",
        &[
            "--name",
            "HoleBeam",
            "--profile-digest",
            &text(at(&rectangle, &["definition"]), "digest"),
            "--material-digest",
            &digest,
            "--start",
            "0,0,0",
            "--end",
            "6000,0,0",
        ],
    );
    let id = text(at(&beam, &["member"]), "element_id");
    run(
        "add-hole",
        &[
            "--id",
            &id,
            "--operation-id",
            "019a7bf0-0000-7000-8000-0000000000d2",
            "--axis-point",
            "0,0,3000",
            "--axis-direction",
            "1,0,0",
            "--diameter",
            "100",
        ],
    );
    run(
        "create-plate",
        &[
            "--width",
            "120",
            "--length",
            "80",
            "--thickness",
            "10",
            "--hole-round",
            "60,40,18",
            "--translation",
            "0,1100,0",
            "--material-digest",
            &digest,
        ],
    );
    let file = p.path("mixed.ifc");
    let (report, _) = export(&p.store, &file);
    assert!(omits(&report, &id, "fabrication"));
    let imported = import(&file, &p.fixture.root, "back", Some(RUSSIA));
    let losses = list(&imported, "losses");
    let mut codes: Vec<_> = losses.iter().map(|loss| text(loss, "code")).collect();
    codes.sort();
    assert_eq!(
        codes,
        [
            "MATERIAL_NOT_IMPORTED",
            "MEMBER_FABRICATION_NOT_IMPORTED",
            "PLATE_NOT_IMPORTED"
        ],
        "{imported:?}"
    );
    assert_eq!(number(&imported, &["counts", "products"]), "2");
    assert_eq!(number(&imported, &["counts", "imported"]), "1");
    assert_eq!(number(&imported, &["counts", "skipped"]), "1");
    let back = inspected(&p.path("back"));
    assert_eq!(back.len(), 1);
    assert!(list(&back[0], "hole_records").is_empty());
    assert_eq!(at(&back[0], &["material_digest"]), &Json::Null);
}
