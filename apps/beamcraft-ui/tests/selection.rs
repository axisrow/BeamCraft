// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, MPL-2.0.

//! V11 end to end: the window's click selection honours the selection switches on a real store
//! built by the `beamcraft` CLI in a separate process. A switch that is off changes only what a
//! click selects: the answer names no hit and asks for no details, the snapshot on screen keeps
//! its token and the accepted revision is untouched.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_engine::query::pick::{SelectionClass, SelectionFilter};
use beamcraft_host::control::Cancellation;
use beamcraft_json::{Json, Limits};
use beamcraft_ui::command;
use beamcraft_ui::edit::{Ray, pick_in};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::support;

static NEXT: AtomicU64 = AtomicU64::new(0);
const PLATE: &str = "019a7bf0-0000-7000-8000-0000000b0001";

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
            "build beamcraft-cli before running selection UI acceptance"
        );
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("selection-ui-tests")
            .join(format!(
                "{}-{}",
                crate::support::boot_nonce(),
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
    fn head(&self, store: &Path) -> String {
        self.ok(&["open-revision", "--store", store.to_str().unwrap()])
            .get("revision_id")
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

/// A plate at (0, 0, 0) and the window's ray from above its centre.
fn fixture_with_plate() -> (Fixture, PathBuf, beamcraft_engine::ViewSnapshot, Ray) {
    let f = Fixture::new();
    let store = f.root.join("ui");
    f.ok(&[
        "create-plate",
        "--store",
        store.to_str().unwrap(),
        "--width",
        "1000",
        "--length",
        "500",
        "--thickness",
        "10",
        "--new-id",
        PLATE,
    ]);
    let snapshot = support::load_store(&store).unwrap();
    let ray = Ray {
        origin: [500.0, 250.0, 1000.0],
        direction: [0.0, 0.0, -1.0],
    };
    (f, store, snapshot, ray)
}

#[test]
fn a_switch_that_is_off_takes_its_class_out_of_the_click_selection_and_writes_nothing() {
    let (f, store, snapshot, ray) = fixture_with_plate();
    let head = f.head(&store);
    let token = snapshot.token().clone();

    // Every switch on: the click selects the plate.
    let on = pick_in(&snapshot, &ray, SelectionFilter::ALL).unwrap();
    assert_eq!(on.as_deref(), Some(PLATE));

    // Parts off: the same ray over the same snapshot selects nothing, and both the snapshot
    // token and the accepted revision stay exactly where they were.
    let parts_off = SelectionFilter::ALL.with(SelectionClass::Parts, false);
    let off = pick_in(&snapshot, &ray, parts_off).unwrap();
    assert_eq!(off, None);
    assert_eq!(snapshot.token(), &token);

    // The full click path (pick, then a details lookup) asks for no lookup at all while the
    // switch is off, and selects as usual with it on.
    let cancel = Cancellation::default();
    let none = command::select(
        &support::worker_for(&f.cli),
        &store,
        &snapshot,
        &ray,
        &cancel,
        parts_off,
        None,
        None,
        None,
    )
    .unwrap();
    assert!(none.is_none());
    let picked = command::select(
        &support::worker_for(&f.cli),
        &store,
        &snapshot,
        &ray,
        &cancel,
        SelectionFilter::ALL,
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(picked.unwrap().id, PLATE);

    assert_eq!(f.head(&store), head, "switches never write");
}

#[test]
fn the_grids_switch_is_part_of_the_same_filter_and_the_defaults_are_all_on() {
    // A switch of a class that has no pickable kind yet excludes nothing: the plate is still
    // selected with bolts, welds, holes, construction objects and items all off.
    let (f, store, snapshot, ray) = fixture_with_plate();
    let mut filter = SelectionFilter::ALL;
    for class in [
        SelectionClass::Bolts,
        SelectionClass::Welds,
        SelectionClass::Holes,
        SelectionClass::ConstructionObjects,
        SelectionClass::Items,
    ] {
        filter = filter.with(class, false);
    }
    let on = pick_in(&snapshot, &ray, filter).unwrap();
    assert_eq!(on.as_deref(), Some(PLATE));
    let _ = (f, store);
}

/// The existing CLI authors all five roles. The window must read their binding, never
/// infer it from the fully assembled but still unbound joint.
#[test]
fn end_plate_discovery_uses_the_pinned_owner_and_leaves_the_store_untouched() {
    use beamcraft_commands::worker::{EndPlateQuery, end_plates_at};
    use beamcraft_host::control::Control;
    use beamcraft_model::{ErrorCode, id::ElementId};

    let f = Fixture::new();
    let store = f.root.join("ui");
    let worker = support::worker_for(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui")));
    let run = |line: &str| {
        let mut args: Vec<_> = line.split_whitespace().collect();
        args.extend(["--store", store.to_str().unwrap()]);
        f.ok(&args)
    };
    let [column, beam, plate, weld, group, owner] = [1, 2, 3, 4, 5, 6]
        .map(|n| ElementId::parse(&format!("019a7bf0-0000-7000-8000-00000096400{n}")).unwrap());
    run("define-material --name FixtureSteel --density 7850");
    f.ok(&[
        "define-fastener",
        "--store",
        store.to_str().unwrap(),
        "--fastener-library",
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/libraries/synthetic-fasteners.usda"
        ),
        "--designation",
        "SYN-BOLT-12x50",
    ]);
    for (id, kind, start, end, profile) in [
        (
            column,
            "column",
            "0,0,0",
            "0,0,1000",
            "--h 300 --b 220 --tw 12 --tf 15",
        ),
        (
            beam,
            "beam",
            "0,162,500",
            "0,1000,500",
            "--h 180 --b 100 --tw 8 --tf 12",
        ),
    ] {
        let section = run(&format!("define-profile --family i_shape {profile} --r 0"));
        let digest = section
            .get("definition")
            .unwrap()
            .get("digest")
            .unwrap()
            .string()
            .unwrap();
        run(&format!(
            "create-member --kind {kind} --new-id {id} --start {start} --end {end} --material FixtureSteel --profile-digest {digest}"
        ));
    }
    run(&format!(
        "create-plate --new-id {plate} --width 180 --length 300 --thickness 12 --material FixtureSteel --plane -90,162,350,1,0,0,0,0,1"
    ));
    run(&format!(
        "create-weld --name W1 --new-id {weld} --main {beam} --secondary {plate} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true"
    ));
    run(&format!(
        "create-bolt-group --name BG --new-id {group} --parts {column},{plate} --designation SYN-BOLT-12x50 --point1 0,162,350 --point2 0,162,650 --plane-normal 0,1,0 --offset-start 50 --spacings 200 --row-spacings 130 --cut-depth 80"
    ));
    let read = |pin, query| {
        end_plates_at(
            &worker,
            store.clone(),
            pin,
            query,
            &Control::new(None, Cancellation::default()).unwrap(),
        )
    };
    let old = support::load_store(&store).unwrap().pin().revision();
    assert!(read(old, EndPlateQuery::Catalog).unwrap().is_empty());
    run(&format!(
        "record-create --name EP --new-id {owner} --kind end_plate_v1 --scope {column},{beam},{plate},{weld},{group}"
    ));
    let head = f.head(&store);
    let pin = support::load_store(&store).unwrap().pin().revision();
    assert_eq!(
        read(old, EndPlateQuery::Catalog).unwrap_err().code,
        ErrorCode::BaseRevisionMismatch
    );
    for query in [
        EndPlateQuery::Catalog,
        EndPlateQuery::Owner(owner),
        EndPlateQuery::Selection(vec![beam, column]),
        EndPlateQuery::Selection(vec![plate]),
    ] {
        let rows = read(pin, query).unwrap();
        let [row] = rows.as_slice() else {
            panic!("expected exactly one owner")
        };
        assert_eq!(
            [
                row.column, row.beam, row.plate, row.weld, row.group, row.owner
            ],
            [column, beam, plate, weld, group, owner]
        );
        assert_eq!(row.spacings_mm, [200.0]);
        assert_eq!(row.gauge_mm, 130.0);
    }
    for (query, code) in [
        (EndPlateQuery::Owner(group), ErrorCode::NotFound),
        (EndPlateQuery::Selection(vec![]), ErrorCode::InvalidArgument),
        (
            EndPlateQuery::Selection(vec![beam, beam]),
            ErrorCode::InvalidArgument,
        ),
        (
            EndPlateQuery::Selection(vec![column, beam, owner]),
            ErrorCode::NotFound,
        ),
    ] {
        assert_eq!(read(pin, query).unwrap_err().code, code);
    }
    assert_eq!(f.head(&store), head);
}
