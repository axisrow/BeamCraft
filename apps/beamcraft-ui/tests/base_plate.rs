// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, MPL-2.0.

//! A base plate of issue 967 at the boundary of the native bolt bench, end to end on a real
//! store built by the `beamcraft` CLI in a separate process and read through the real
//! `beamcraft-usd-worker`. The bench lists the anchor group with its anchor definition, and it
//! can neither edit the driven group by its own id nor address the owner: the pattern of a
//! base plate is edited through its owner only. A refused bench edit writes nothing. Nothing
//! here runs the window: the catalog, the preview and the form of the native base plate are
//! not part of this suite.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_commands::bolt::{BoltGroupView, GroupInput};
use beamcraft_commands::worker::{BoltEdit, EditBoltGroup, bolt_groups_at, edit_bolt_group_at};
use beamcraft_host::control::{Cancellation, Control};
use beamcraft_json::{Json, Limits};
use beamcraft_model::{ErrorCode, id::ElementId};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use steel::model::command::{BoltLength, BoltSpacing};
use steel::model::fastener::{FastenerKind, HoleMode, HoleType};

use crate::support;

static NEXT: AtomicU64 = AtomicU64::new(0);
const DIN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/europe/din-fasteners.usda"
);
const COLUMN: &str = "019a7bf0-0000-7000-8000-000000967501";
const PLATE: &str = "019a7bf0-0000-7000-8000-000000967502";
const ANCHORS: &str = "019a7bf0-0000-7000-8000-000000967503";
const OWNER: &str = "019a7bf0-0000-7000-8000-000000967504";

struct Fixture {
    root: PathBuf,
    cli: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let cli = Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))
            .parent()
            .unwrap()
            .join(format!("beamcraft{}", std::env::consts::EXE_SUFFIX));
        assert!(
            cli.is_file(),
            "build beamcraft-cli before running base plate acceptance"
        );
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("base-plate-ui-tests")
            .join(format!(
                "{}-{}",
                support::boot_nonce(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&root).unwrap();
        let f = Self { root, cli };
        f.ok(&[
            "create-project",
            "--parent",
            f.path().to_str().unwrap(),
            "--name",
            "ui",
        ]);
        f
    }
    fn path(&self) -> &Path {
        &self.root
    }
    fn run(&self, args: &[&str]) -> (i32, Json) {
        let out = Command::new(&self.cli).args(args).output().unwrap();
        (
            out.status.code().unwrap(),
            beamcraft_json::decode(&out.stdout, &Limits::DEFAULT).unwrap(),
        )
    }
    fn ok(&self, args: &[&str]) -> Json {
        let (exit, json) = self.run(args);
        assert_eq!(exit, 0, "{args:?}: {json:?}");
        json
    }
    /// The revision the head is at.
    fn head(&self, store: &Path) -> String {
        self.ok(&["open-revision", "--store", store.to_str().unwrap()])
            .get("revision_id")
            .unwrap()
            .string()
            .unwrap()
            .to_owned()
    }
    /// The manifest the next atomic batch must name.
    fn manifest(&self, store: &Path) -> String {
        self.ok(&["open-revision", "--store", store.to_str().unwrap()])
            .get("manifest_digest")
            .unwrap()
            .string()
            .unwrap()
            .to_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Every file under `root` with its bytes, in path order: what a write would change. The
/// store's empty advisory lock files are left out: holding one is not a write.
fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn visit(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, out);
            } else if path.extension().is_none_or(|ext| ext != "lock") {
                out.push((path.clone(), std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    visit(root, &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The listed group as the bench would resend it, with one other gauge.
fn input_of(group: &BoltGroupView) -> GroupInput {
    let spec = &group.spec;
    GroupInput {
        parts: group.parts.clone(),
        point1_mm: spec.point1_mm,
        point2_mm: spec.point2_mm,
        plane_normal_mm: spec.plane_normal_mm,
        rotation_rad: spec.rotation_rad,
        on_plane_mm: spec.on_plane_mm,
        depth_mm: spec.depth_mm,
        offset_start_mm: spec.offset_start_mm,
        spacing: BoltSpacing::Spacings(spec.spacings_mm.clone()),
        row_spacings_mm: Some(vec![160.0]),
        washer_under_head: Some(spec.washer_under_head),
        washer_under_nut: Some(spec.washer_under_nut),
        length: Some(BoltLength::Fixed(spec.length_mm)),
        hole_mode: Some(HoleMode::Generate),
        hole_clearance_mm: spec.hole_clearance_mm,
        hole_diameter_mm: None,
        cut_depth_mm: spec.cut_depth_mm,
        hole_type: Some(HoleType::Round),
    }
}

/// The existing CLI makes the component: a column on a plate that four anchor rods hold down.
/// Every dimension is a fixture value; the clip of the issue shows no base plate parameter.
fn base_plate(f: &Fixture, store: &Path) {
    let run = |line: &str| {
        let mut args: Vec<_> = line.split_whitespace().collect();
        args.extend(["--store", store.to_str().unwrap()]);
        f.ok(&args)
    };
    run("define-material --name FixtureSteel --density 7850");
    f.ok(&[
        "define-fastener",
        "--store",
        store.to_str().unwrap(),
        "--fastener-library",
        DIN,
        "--designation",
        "ANCHOR-M30",
    ]);
    let section = run("define-profile --family i_shape --h 300 --b 300 --tw 12 --tf 15 --r 0");
    let digest = section
        .get("definition")
        .unwrap()
        .get("digest")
        .unwrap()
        .string()
        .unwrap();
    run(&format!(
        "create-member --kind column --new-id {COLUMN} --start 0,0,0 --end 0,0,1000 --material FixtureSteel --profile-digest {digest}"
    ));
    let base = f.manifest(store);
    let line =
        |tokens: &[&str]| Json::Array(tokens.iter().map(|token| Json::text(*token)).collect());
    let script = Json::Array(vec![
        line(&[
            "create-plate",
            "--name",
            "BP1",
            "--material",
            "FixtureSteel",
            "--new-id",
            PLATE,
            "--width",
            "560",
            "--length",
            "400",
            "--thickness",
            "20",
            "--thickness-side",
            "bottom",
            "--plane",
            "-280,-200,0,1,0,0,0,1,0",
            "--op-id",
            "019a7bf0-0000-7000-8000-000000967511",
        ]),
        line(&[
            "create-bolt-group",
            "--name",
            "AN1",
            "--new-id",
            ANCHORS,
            "--parts",
            PLATE,
            "--designation",
            "ANCHOR-M30",
            "--point1",
            "-280,0,0",
            "--point2",
            "280,0,0",
            "--plane-normal",
            "0,0,-1",
            "--offset-start",
            "80",
            "--count",
            "2",
            "--offset-end",
            "80",
            "--row-spacings",
            "200",
            "--length-mode",
            "fixed",
            "--length",
            "400",
            "--op-id",
            "019a7bf0-0000-7000-8000-000000967512",
        ]),
        line(&[
            "record-create",
            "--name",
            "BP",
            "--kind",
            "base_plate_v1",
            "--scope",
            &format!("{COLUMN},{PLATE},{ANCHORS}"),
            "--new-id",
            OWNER,
            "--op-id",
            "019a7bf0-0000-7000-8000-000000967513",
        ]),
    ]);
    let path = f.root.join("base-plate.json");
    std::fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    f.ok(&[
        "run-script",
        "--store",
        store.to_str().unwrap(),
        "--file",
        path.to_str().unwrap(),
        "--atomic-base",
        &base,
    ]);
}

#[test]
fn the_bench_lists_anchor_rods_by_their_kind_and_cannot_edit_a_driven_base_plate() {
    let f = Fixture::new();
    let store = f.root.join("ui");
    let worker = support::worker_for(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui")));
    base_plate(&f, &store);
    let control = Control::new(None, Cancellation::default()).unwrap();

    // The real worker lists the group with the definition it pins: an anchor, not a bolt.
    let listing = bolt_groups_at(&worker, store.clone(), &control).unwrap();
    let [group] = listing.groups.as_slice() else {
        panic!("expected exactly one bolt group")
    };
    assert_eq!(group.id, ElementId::parse(ANCHORS).unwrap());
    assert_eq!(group.parts, [ElementId::parse(PLATE).unwrap()]);
    let pinned = group.pinned.as_ref().expect("the group pins a definition");
    assert_eq!(pinned.spec.kind, FastenerKind::Anchor);
    assert_eq!(pinned.spec.designation.as_deref(), Some("ANCHOR-M30"));
    assert_eq!(pinned.spec.nominal_diameter_mm, 30.0);
    // No head: the top nut is the nut at the embedded end, and the hole is oversize.
    assert_eq!(
        pinned.spec.head_across_flats_mm,
        pinned.spec.nut_across_flats_mm.unwrap()
    );
    assert_eq!(
        pinned.spec.head_height_mm,
        pinned.spec.nut_height_mm.unwrap()
    );
    assert_eq!(pinned.spec.hole_clearance_mm, 6.0);
    assert_eq!(pinned.spec.lengths_mm, [300.0, 400.0, 500.0, 600.0]);
    assert_eq!(group.spec.length_mode, "fixed");
    assert_eq!(group.spec.length_mm, 400.0);
    assert_eq!(group.spec.spacings_mm, [400.0]);
    assert_eq!(group.spec.row_spacings_mm, [200.0]);

    // The bench cannot edit the anchors by their group id: the base plate owns the pattern.
    let head = f.head(&store);
    let before = tree(&store);
    let bench = |target: &str| EditBoltGroup {
        store: store.clone(),
        actor: None,
        name: group.name.clone(),
        input: input_of(group),
        edit: BoltEdit::Update {
            target: ElementId::parse(target).unwrap(),
            repin: None,
        },
    };
    let driven = edit_bolt_group_at(&worker, bench(ANCHORS), &control).unwrap_err();
    assert_eq!(driven.code, ErrorCode::DependencyConflict);
    assert!(
        driven.message.contains("base plate is driven"),
        "{}",
        driven.message
    );
    // Nor by the owner's id: the owner is a record, not a group the bench edits.
    let owner = edit_bolt_group_at(&worker, bench(OWNER), &control).unwrap_err();
    assert_eq!(owner.code, ErrorCode::NotFound);
    assert_eq!(f.head(&store), head);
    assert_eq!(tree(&store), before, "a refused bench edit writes nothing");
}
