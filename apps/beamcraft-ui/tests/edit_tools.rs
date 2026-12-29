// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, MPL-2.0.

//! Native model edits and history steps through the model worker, compared with the CLI.
//! Store and viewport checks cover placement, mesh, world bounds, selection and refusals.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_engine::Representation;
use beamcraft_engine::query::pick::SelectionFilter;
use beamcraft_host::control::Cancellation;
use beamcraft_json::{Json, Limits};
use beamcraft_ui::camera::Camera;
use beamcraft_ui::command;
use beamcraft_ui::edit::{EditKind, Editor, Target, ndc_of, pick_in, pick_point_in, ray_through};
use beamcraft_ui::scene::Scene;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

const A: &str = "019a7bf0-0000-7000-8000-00000000a001";
const B: &str = "019a7bf0-0000-7000-8000-00000000a002";
const IBEAM: &str = "019a7bf0-0000-7000-8000-00000000a003";
const HOLED: &str = "019a7bf0-0000-7000-8000-00000000a004";

use crate::support;

fn cli() -> Option<PathBuf> {
    support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui")))
}

struct Stores {
    root: PathBuf,
}

impl Stores {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("v05-2-tests")
            .join(format!(
                "run-{}-{}",
                crate::support::boot_nonce(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ui")).unwrap();
        std::fs::create_dir_all(root.join("hand")).unwrap();
        Self { root }
    }
    fn ui(&self) -> PathBuf {
        self.root.join("ui")
    }
    fn hand(&self) -> PathBuf {
        self.root.join("hand")
    }
    fn workspace(&self) -> PathBuf {
        self.root.join("workspace")
    }
}

impl Drop for Stores {
    fn drop(&mut self) {
        assert!(self.root.is_absolute() && self.root.file_name().is_some());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn by_hand(cli: &Path, args: &[&str]) -> (i32, Json) {
    let output = Command::new(cli).args(args).output().unwrap();
    let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
    (output.status.code().unwrap(), body)
}

fn ok(cli: &Path, args: &[&str]) -> Json {
    let (code, body) = by_hand(cli, args);
    assert_eq!(code, 0, "{args:?}: {body:?}");
    body
}

fn at<'a>(json: &'a Json, path: &[&str]) -> &'a Json {
    path.iter().fold(json, |j, k| j.get(k).unwrap())
}

fn text(json: &Json, path: &[&str]) -> String {
    at(json, path).string().unwrap().to_owned()
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Two plates, A at the origin and B 3 m away, with fixed ids.
fn two_plates(cli: &Path, store: &Path) {
    let store = s(store);
    ok(
        cli,
        &[
            "create-plate",
            "--store",
            store,
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--name",
            "A",
            "--new-id",
            A,
        ],
    );
    ok(
        cli,
        &[
            "create-plate",
            "--store",
            store,
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--name",
            "B",
            "--translation",
            "3000,0,0",
            "--new-id",
            B,
        ],
    );
}

/// What the store holds about the plates: (id, translation, mesh digest, world bounds), by id.
fn state(cli: &Path, store: &Path) -> Vec<(String, String, String, String)> {
    let reply = ok(cli, &["inspect-elements", "--store", s(store)]);
    let plates = at(&reply, &["plates"]).array().unwrap();
    let snapshot = at(&reply, &["snapshot", "elements"]).array().unwrap();
    plates
        .iter()
        .map(|p| {
            let id = text(p, &["element_id"]);
            let bounds = snapshot
                .iter()
                .find(|e| text(e, &["id"]) == id)
                .map(|e| {
                    format!(
                        "{:?}{:?}",
                        at(e, &["world_min_mm"]),
                        at(e, &["world_max_mm"])
                    )
                })
                .unwrap_or_default();
            (
                id,
                format!("{:?}", at(p, &["placement", "translation_mm"])),
                text(p, &["mesh_digest"]),
                bounds,
            )
        })
        .collect()
}

fn head(cli: &Path, store: &Path) -> String {
    text(
        &ok(cli, &["open-revision", "--store", s(store)]),
        &["revision_id"],
    )
}

fn target(store: &Path) -> Target<'_> {
    Target {
        store,
        workspace: None,
    }
}

/// Selects `id` the way the window does after a click: the details from the engine's inspection.
fn select(cli: &Path, store: &Path, editor: &mut Editor, id: &str) {
    editor.select(command::element_info(&support::worker_for(cli), store, id).unwrap());
}

/// Runs a staged edit exactly as the window's Commit does.
fn commit(
    cli: &Path,
    editor: &mut Editor,
    kind: EditKind,
    target: Target<'_>,
) -> Result<beamcraft_ui::edit::Edited, beamcraft_ui::tools::ToolError> {
    editor.preview(kind, target).unwrap();
    let edit = editor.begin_commit(target).unwrap();
    let result = command::commit_edit(&support::worker_for(cli), edit);
    editor.finish();
    result
}

/// V13 acceptance: with the orthographic projection on, the pixel of a plate's top-face centre
/// still names that plate (picking) and the ray meets the plate at the clicked point (snaps).
#[test]
fn an_orthographic_click_picks_and_snaps_like_the_perspective_one() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    two_plates(&cli, &stores.ui());
    let snapshot = support::load_store(&stores.ui()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let (framing_target, extent) = scene.framing();
    let aspect = 1.6;
    let mut camera = Camera::new(framing_target, extent, aspect).unwrap();
    camera.set_projection(true);
    let view = camera.view(aspect).unwrap();
    let size = [1600.0f32, 1000.0];
    for (id, world) in [(A, [500.0, 250.0, 10.0]), (B, [3500.0, 250.0, 10.0])] {
        let relative = [0, 1, 2].map(|i| (world[i] - scene.origin_mm[i]) as f32);
        let [nx, ny, _] = view.project(relative);
        let pixel = [(nx * 0.5 + 0.5) * size[0], (0.5 - ny * 0.5) * size[1]];
        let ndc = ndc_of(pixel, [0.0, 0.0], size).unwrap();
        let ray = ray_through(&view, ndc, scene.origin_mm).unwrap();
        // Picking: the window's own query finds the plate under the pixel.
        assert_eq!(
            pick_in(&snapshot, &ray, SelectionFilter::ALL)
                .unwrap()
                .as_deref(),
            Some(id)
        );
        // Snapping: a placement click meets the plate at the point the pixel shows.
        let (point, element) = pick_point_in(&snapshot, &ray).unwrap().unwrap();
        assert_eq!(element, id);
        for axis in 0..3 {
            assert!(
                (point[axis] - world[axis]).abs() < 1.0,
                "{id}: {point:?} vs {world:?}"
            );
        }
    }
    // A pixel on empty space still selects nothing.
    let ray = ray_through(&view, [-0.99, 0.99], scene.origin_mm).unwrap();
    assert_eq!(
        pick_in(&snapshot, &ray, SelectionFilter::ALL).unwrap(),
        None
    );
}

#[test]
fn a_click_selects_what_the_engine_picks() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    two_plates(&cli, &stores.ui());
    let snapshot = support::load_store(&stores.ui()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let (framing_target, extent) = scene.framing();
    let aspect = 1.6;
    let camera = Camera::new(framing_target, extent, aspect).unwrap();
    let view = camera.view(aspect).unwrap();
    // The pixel of the middle of each plate's top face, in a 1600 x 1000 viewport.
    let size = [1600.0f32, 1000.0];
    for (id, world) in [(A, [500.0, 250.0, 10.0]), (B, [3500.0, 250.0, 10.0])] {
        let relative = [0, 1, 2].map(|i| (world[i] - scene.origin_mm[i]) as f32);
        let [nx, ny, _] = view.project(relative);
        let pixel = [(nx * 0.5 + 0.5) * size[0], (0.5 - ny * 0.5) * size[1]];
        let ndc = ndc_of(pixel, [0.0, 0.0], size).unwrap();
        let ray = ray_through(&view, ndc, scene.origin_mm).unwrap();
        // The window picks in its own process on the snapshot it shows.
        let selected = command::select(
            &support::worker_for(&cli),
            &stores.ui(),
            &snapshot,
            &ray,
            &Cancellation::default(),
            SelectionFilter::ALL,
            None,
            None,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(selected.id, id);
        let info = selected.info.unwrap();
        // The details of the same one-element reply agree with the light report.
        assert_eq!(selected.details.unwrap().info(), info);
        assert_eq!(info.kind, "plate");
        assert_eq!(info.name, if id == A { "A" } else { "B" });
        assert_eq!(
            info.translation_mm,
            if id == A {
                [0.0; 3]
            } else {
                [3000.0, 0.0, 0.0]
            }
        );
    }
    // A pixel on empty space (the top-left corner) selects nothing.
    let ray = ray_through(&view, [-0.99, 0.99], scene.origin_mm).unwrap();
    assert_eq!(
        pick_in(&snapshot, &ray, SelectionFilter::ALL).unwrap(),
        None
    );
    let picked = command::select(
        &support::worker_for(&cli),
        &stores.ui(),
        &snapshot,
        &ray,
        &Cancellation::default(),
        SelectionFilter::ALL,
        None,
        None,
        None,
    )
    .unwrap();
    assert!(picked.is_none());
    // A click that is not inside the view is not a click.
    assert!(ndc_of([1700.0, 10.0], [0.0, 0.0], size).is_none());
}

#[test]
fn a_click_selects_an_i_section_member_and_a_holed_plate() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let ui = stores.ui();
    let store = s(&ui);
    // The shapes of the issue #63 reproducer: an invented I-section member and a plate with a
    // round through hole. Neither body has box FeatureIds, so before the engine's mesh pick a
    // click on either cleared the selection.
    let profile = text(
        &ok(
            &cli,
            &[
                "define-profile",
                "--store",
                store,
                "--family",
                "i_shape",
                "--h",
                "200",
                "--b",
                "100",
                "--tw",
                "6",
                "--tf",
                "10",
                "--r",
                "0",
            ],
        ),
        &["definition", "digest"],
    );
    ok(
        &cli,
        &[
            "create-member",
            "--store",
            store,
            "--start",
            "0,0,0",
            "--end",
            "1000,0,0",
            "--translation",
            "0,400,0",
            "--profile-digest",
            &profile,
            "--name",
            "I",
            "--new-id",
            IBEAM,
        ],
    );
    ok(
        &cli,
        &[
            "create-plate",
            "--store",
            store,
            "--width",
            "300",
            "--length",
            "300",
            "--thickness",
            "10",
            "--hole-round",
            "150,150,100",
            "--translation",
            "300,800,0",
            "--name",
            "P",
            "--new-id",
            HOLED,
        ],
    );
    let snapshot = support::load_store(&stores.ui()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let (framing_target, extent) = scene.framing();
    let aspect = 1.6;
    let camera = Camera::new(framing_target, extent, aspect).unwrap();
    let view = camera.view(aspect).unwrap();
    let size = [1600.0f32, 1000.0];
    // A pixel on the I-beam's top flange (h is world-up, so its surface is at z = 100) and one
    // on solid plate material beside the hole: each click selects the part and loads its
    // properties, and the CLI's own pick answers the same element.
    for (id, world, kind, translation) in [
        (IBEAM, [500.0, 400.0, 100.0], "beam", [0.0, 400.0, 0.0]),
        (HOLED, [350.0, 850.0, 10.0], "plate", [300.0, 800.0, 0.0]),
    ] {
        let relative = [0, 1, 2].map(|i| (world[i] - scene.origin_mm[i]) as f32);
        let [nx, ny, _] = view.project(relative);
        let pixel = [(nx * 0.5 + 0.5) * size[0], (0.5 - ny * 0.5) * size[1]];
        let ndc = ndc_of(pixel, [0.0, 0.0], size).unwrap();
        let ray = ray_through(&view, ndc, scene.origin_mm).unwrap();
        let selected = command::select(
            &support::worker_for(&cli),
            &stores.ui(),
            &snapshot,
            &ray,
            &Cancellation::default(),
            SelectionFilter::ALL,
            None,
            None,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(selected.id, id);
        let info = selected.info.unwrap();
        assert_eq!(info.kind, kind);
        assert_eq!(info.translation_mm, translation);
    }
}

#[test]
fn a_move_from_the_tool_equals_the_move_by_hand() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    two_plates(&cli, &stores.ui());
    two_plates(&cli, &stores.hand());
    let mut editor = Editor::default();
    select(&cli, &stores.ui(), &mut editor, A);
    // The plain form the properties panel shows too, no trailing ".0" (issue 562 item 51).
    assert_eq!(editor.move_to, ["0", "0", "0"]);
    editor.move_to = ["250".into(), "-125.5".into(), "40".into()];
    let ui = stores.ui();
    let done = commit(&cli, &mut editor, EditKind::Move, target(&ui)).unwrap();
    assert_eq!(done.element_id.as_deref(), Some(A));
    ok(
        &cli,
        &[
            "update-element",
            "--store",
            s(&stores.hand()),
            "--id",
            A,
            "--translation",
            "250,-125.5,40",
        ],
    );
    assert_eq!(state(&cli, &stores.ui()), state(&cli, &stores.hand()));
    // The reply names the accepted revision: the head of the store.
    let head_reply = ok(&cli, &["open-revision", "--store", s(&stores.ui())]);
    assert_eq!(
        done.manifest_digest,
        text(&head_reply, &["manifest_digest"])
    );
    assert_eq!(done.sequence, 3);
    // The moved plate is the other one's neighbour now: the selection re-reads the new place.
    select(&cli, &stores.ui(), &mut editor, A);
    assert_eq!(
        editor.selected().unwrap().translation_mm,
        [250.0, -125.5, 40.0]
    );
}

#[test]
fn a_turned_and_a_mirrored_selection_match_the_cli() {
    use beamcraft_commands::transform::SelectionTransform;
    use beamcraft_commands::worker::{CopySelection, TransformParts, transform_parts_at};
    use beamcraft_host::control::Control;
    use beamcraft_model::id::ElementId;
    use steel::model::command::{ElementMirror, ElementRotate};

    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let (ui, hand) = (stores.ui(), stores.hand());
    two_plates(&cli, &ui);
    two_plates(&cli, &hand);
    let worker = support::worker_for(&cli);
    let control = Control::new(None, Cancellation::default()).unwrap();
    let ids = [A, B].map(|id| ElementId::parse(id).unwrap()).to_vec();
    let both = format!("{A},{B}");
    let turn = SelectionTransform::Rotate(ElementRotate {
        pivot_mm: [1000.0, 0.0, 0.0],
        axis: [0.0, 0.0, 1.0],
        angle_rad: 0.5,
    });
    let turned = [
        "--rotate-about",
        "1000,0,0",
        "--rotate-axis",
        "0,0,1",
        "--rotate-angle",
        "0.5",
    ];
    let mirror = SelectionTransform::Mirror(ElementMirror {
        point_mm: [0.0, -2000.0, 0.0],
        normal: [0.0, 1.0, 0.0],
    });
    let mirrored = ["--mirror-point", "0,-2000,0", "--mirror-normal", "0,1,0"];
    // The copies have identities of their own: the places and bodies are compared.
    let places = |store: &Path| {
        let mut all: Vec<_> = state(&cli, store)
            .into_iter()
            .map(|(_, place, mesh, bounds)| (place, mesh, bounds))
            .collect();
        all.sort();
        all
    };
    for (transform, options) in [(turn, turned.as_slice()), (mirror, mirrored.as_slice())] {
        let before = places(&ui);
        let change = transform_parts_at(
            &worker,
            TransformParts {
                store: ui.clone(),
                actor: None,
                ids: ids.clone(),
                transform,
            },
            &control,
        )
        .unwrap();
        assert_eq!(change.revision.id, head(&cli, &ui));
        let by_id = [&["--store", s(&hand), "--id", &both], options].concat();
        ok(&cli, &[&["transform-elements"], by_id.as_slice()].concat());
        assert_ne!(places(&ui), before);
        assert_eq!(places(&ui), places(&hand));
        command::commit_copy_selection(
            &worker,
            CopySelection {
                store: ui.clone(),
                actor: None,
                sources: ids.clone(),
                transform,
            },
        )
        .unwrap();
        ok(&cli, &[&["copy-element"], by_id.as_slice()].concat());
        assert_eq!(places(&ui), places(&hand));
    }
    assert_eq!(places(&ui).len(), 6);
}

#[test]
fn a_copy_and_a_delete_from_the_tool_equal_the_same_by_hand() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    two_plates(&cli, &stores.ui());
    two_plates(&cli, &stores.hand());
    let ui = stores.ui();
    let mut editor = Editor::default();
    select(&cli, &ui, &mut editor, A);
    editor.copy_offset = ["0".into(), "800".into(), "0".into()];
    let copied = commit(&cli, &mut editor, EditKind::Copy, target(&ui)).unwrap();
    let copy_id = copied.element_id.unwrap();
    assert_ne!(copy_id, A);
    ok(
        &cli,
        &[
            "copy-element",
            "--store",
            s(&stores.hand()),
            "--id",
            A,
            "--offset",
            "0,800,0",
            "--new-id",
            &copy_id,
        ],
    );
    assert_eq!(state(&cli, &ui), state(&cli, &stores.hand()));
    // The copy shares the source's body and sits where the offset put it.
    let all = state(&cli, &ui);
    let source = all.iter().find(|e| e.0 == A).unwrap();
    let copy = all.iter().find(|e| e.0 == copy_id).unwrap();
    assert_eq!(source.2, copy.2);
    assert_ne!(source.1, copy.1);
    // Delete the copy.
    select(&cli, &ui, &mut editor, &copy_id);
    let deleted = commit(&cli, &mut editor, EditKind::Delete, target(&ui)).unwrap();
    assert_eq!(deleted.element_id.as_deref(), Some(copy_id.as_str()));
    ok(
        &cli,
        &[
            "delete-element",
            "--store",
            s(&stores.hand()),
            "--id",
            &copy_id,
        ],
    );
    assert_eq!(state(&cli, &ui), state(&cli, &stores.hand()));
    assert_eq!(state(&cli, &ui).len(), 2);
    // The deleted element is gone from the accepted revision.
    assert_eq!(
        command::element_info(&support::worker_for(&cli), &ui, &copy_id)
            .unwrap_err()
            .code,
        "NOT_FOUND"
    );
}

#[test]
fn a_cancelled_preview_publishes_nothing() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    two_plates(&cli, &stores.ui());
    let ui = stores.ui();
    let before = head(&cli, &ui);
    let mut editor = Editor::default();
    select(&cli, &ui, &mut editor, A);
    editor.preview(EditKind::Delete, target(&ui)).unwrap();
    assert!(editor.can_commit(target(&ui)));
    editor.cancel();
    assert!(editor.begin_commit(target(&ui)).is_none());
    assert_eq!(head(&cli, &ui), before);
    assert_eq!(state(&cli, &ui).len(), 2);
}

#[test]
fn an_engine_refusal_reaches_the_panel_with_its_code_and_publishes_nothing() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    two_plates(&cli, &stores.ui());
    two_plates(&cli, &stores.hand());
    let ui = stores.ui();
    // A translation beyond the coordinate cap is the engine's to refuse.
    let mut editor = Editor::default();
    select(&cli, &ui, &mut editor, A);
    editor.move_to = ["1e12".into(), "0".into(), "0".into()];
    let before = head(&cli, &ui);
    let error = commit(&cli, &mut editor, EditKind::Move, target(&ui)).unwrap_err();
    let (code, hand) = by_hand(
        &cli,
        &[
            "update-element",
            "--store",
            s(&stores.hand()),
            "--id",
            A,
            "--translation",
            "1e12,0,0",
        ],
    );
    assert_eq!(code, 2);
    assert_eq!(error.code, text(&hand, &["code"]));
    assert_eq!(error.message, text(&hand, &["message"]));
    assert_eq!(head(&cli, &ui), before);
    // A weld stops the delete of a welded part (no cascade).
    ok(
        &cli,
        &[
            "create-weld",
            "--store",
            s(&ui),
            "--name",
            "W",
            "--main",
            A,
            "--secondary",
            B,
            "--size",
            "6",
            "--location",
            "workshop",
            "--side",
            "both",
        ],
    );
    let before = head(&cli, &ui);
    select(&cli, &ui, &mut editor, A);
    let error = commit(&cli, &mut editor, EditKind::Delete, target(&ui)).unwrap_err();
    assert_eq!(error.code, "DEPENDENCY_CONFLICT");
    assert_eq!(head(&cli, &ui), before);
}

#[test]
fn undo_and_redo_run_in_a_workspace_and_never_touch_the_published_store() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let published = stores.hand();
    two_plates(&cli, &published);
    let workspace = stores.workspace();
    ok(
        &cli,
        &[
            "create-workspace",
            "--store",
            s(&published),
            "--workspace-dir",
            s(&workspace),
        ],
    );
    let published_head = head(&cli, &published);
    let published_state = state(&cli, &published);
    let work = Target {
        store: &workspace,
        workspace: Some(&workspace),
    };
    let mut editor = Editor::default();
    select(&cli, &workspace, &mut editor, A);
    editor.move_to = ["10".into(), "20".into(), "30".into()];
    commit(&cli, &mut editor, EditKind::Move, work).unwrap();
    let moved = state(&cli, &workspace);
    assert_ne!(moved, published_state);
    // Undo restores the earlier state, redo the edit again.
    let undo = editor.begin_direct(EditKind::Undo, work).unwrap().unwrap();
    let undone = command::commit_edit(&support::worker_for(&cli), undo).unwrap();
    editor.finish();
    assert_eq!(undone.kind, EditKind::Undo);
    assert_eq!(state(&cli, &workspace), published_state);
    let redo = editor.begin_direct(EditKind::Redo, work).unwrap().unwrap();
    command::commit_edit(&support::worker_for(&cli), redo).unwrap();
    editor.finish();
    assert_eq!(state(&cli, &workspace), moved);
    // Nothing to undo any more after undoing everything: the engine's refusal is shown.
    for _ in 0..3 {
        let undo = editor.begin_direct(EditKind::Undo, work).unwrap().unwrap();
        let result = command::commit_edit(&support::worker_for(&cli), undo);
        editor.finish();
        if let Err(e) = result {
            assert_eq!(e.code, "INVALID_ARGUMENT");
            break;
        }
    }
    // The published store did not move.
    assert_eq!(head(&cli, &published), published_head);
    assert_eq!(state(&cli, &published), published_state);
}

#[test]
fn arrays_match_the_cli_and_refuse_oversized_counts_with_only_the_worker_installed() {
    use beamcraft_commands::worker::{ArrayParts, array_parts_at};
    use beamcraft_host::control::Control;
    use beamcraft_model::{ErrorCode, id::ElementId};
    use steel::model::command::ArrayStep;

    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let native = stores.ui();
    let hand = stores.hand();
    two_plates(&cli, &native);
    two_plates(&cli, &hand);
    let installed = support::worker_for(&cli);
    let worker = stores.root.join(installed.file_name().unwrap());
    std::fs::copy(installed, &worker).unwrap();
    assert!(!stores.root.join(cli.file_name().unwrap()).exists());
    let control = Control::new(None, Cancellation::default()).unwrap();
    let source = ElementId::parse(B).unwrap();
    let create = |step, count| ArrayParts {
        store: native.clone(),
        actor: None,
        source,
        name: None,
        step,
        count,
        op: None,
    };
    let linear = ArrayStep::Linear {
        direction: [0.0, 1.0, 0.0],
        distances_mm: vec![750.0; 2],
    };
    assert_eq!(
        array_parts_at(&worker, create(linear.clone(), 2), &control).unwrap(),
        2
    );
    ok(
        &cli,
        &[
            "array-linear",
            "--store",
            s(&hand),
            "--id",
            B,
            "--direction",
            "0,1,0",
            "--distances",
            "2*750",
        ],
    );
    let polar = ArrayStep::Polar {
        point_mm: [0.0; 3],
        axis: [0.0, 0.0, 1.0],
        angle_rad: 0.25,
    };
    assert_eq!(
        array_parts_at(&worker, create(polar, 2), &control).unwrap(),
        2
    );
    ok(
        &cli,
        &[
            "array-polar",
            "--store",
            s(&hand),
            "--id",
            B,
            "--count",
            "2",
            "--point",
            "0,0,0",
            "--axis",
            "0,0,1",
            "--angle",
            "0.25",
        ],
    );
    let placements = |store| {
        let mut rows: Vec<_> = state(&cli, store)
            .into_iter()
            .map(|(_, translation, mesh, bounds)| (translation, mesh, bounds))
            .collect();
        rows.sort();
        rows
    };
    assert_eq!(placements(&native), placements(&hand));

    let revision = head(&cli, &native);
    let large = format!("{}*750", usize::MAX);
    let (exit, refused) = by_hand(
        &cli,
        &[
            "array-linear",
            "--store",
            s(&native),
            "--id",
            B,
            "--direction",
            "0,1,0",
            "--distances",
            &large,
        ],
    );
    let error = array_parts_at(&worker, create(linear, usize::MAX), &control).unwrap_err();
    assert_eq!(exit, 2);
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(text(&refused, &["code"]), error.code.as_str());
    assert_eq!(head(&cli, &native), revision);
}

/// A committed array whose reply the caller lost resolves by its operation identity instead of
/// writing a second array. The double is a stand-in worker that forwards the piped request to
/// the real worker, lets it commit and exit, and then drops the successful reply (the
/// `cancel.rs` stand-in pattern; Unix-only like that test).
#[cfg(unix)]
#[test]
fn a_lost_reply_after_a_committed_array_resolves_by_operation_identity() {
    use beamcraft_commands::worker::{ArrayParts, array_parts_at};
    use beamcraft_host::control::Control;
    use beamcraft_model::{ErrorCode, id::ElementId};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use steel::model::command::ArrayStep;

    const FIRST_OP: &str = "019a7bf0-0000-7000-8000-00000000e001";
    const SECOND_OP: &str = "019a7bf0-0000-7000-8000-00000000e002";

    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let native = stores.ui();
    ok(
        &cli,
        &[
            "create-plate",
            "--store",
            s(&native),
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--name",
            "B",
            "--new-id",
            B,
        ],
    );
    let real = support::worker_for(&cli);
    let worker = stores.root.join(real.file_name().unwrap());
    std::fs::copy(&real, &worker).unwrap();
    assert!(!stores.root.join(cli.file_name().unwrap()).exists());
    // The stand-in double: forwards the piped request to the real worker (which commits and
    // exits successfully), then answers the caller with nothing at all.
    let piped = stores.root.join("lost-request");
    let double = stores.root.join("lost-reply-worker");
    fs::write(
        &double,
        format!(
            "#!/bin/sh\ncat > '{}'\n'{}' < '{}' > /dev/null 2>&1\nrm -f '{}'\n",
            piped.display(),
            real.display(),
            piped.display(),
            piped.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&double, fs::Permissions::from_mode(0o755)).unwrap();
    let control = Control::new(None, Cancellation::default()).unwrap();
    let source = ElementId::parse(B).unwrap();
    let step = ArrayStep::Linear {
        direction: [0.0, 1.0, 0.0],
        distances_mm: vec![750.0; 2],
    };
    let request = |op: Option<&str>| ArrayParts {
        store: native.clone(),
        actor: None,
        source,
        name: None,
        step: step.clone(),
        count: 2,
        op: op.map(str::to_owned),
    };

    // The first submit commits through the real worker, but its reply is dropped.
    let first = array_parts_at(&double, request(Some(FIRST_OP)), &control).unwrap_err();
    assert_eq!(first.code, ErrorCode::OutcomeUnknown);
    assert_eq!(state(&cli, &native).len(), 3);
    let committed = head(&cli, &native);

    // Resubmitting the same logical operation resolves it without a second write.
    assert_eq!(
        array_parts_at(&worker, request(Some(FIRST_OP)), &control).unwrap(),
        2
    );
    assert_eq!(state(&cli, &native).len(), 3);
    assert_eq!(head(&cli, &native), committed);

    // An intentionally new array with the same parameters still creates its copies.
    assert_eq!(
        array_parts_at(&worker, request(Some(SECOND_OP)), &control).unwrap(),
        2
    );
    assert_eq!(state(&cli, &native).len(), 5);
}

#[test]
fn fabrication_through_the_worker_matches_the_cli_and_keeps_refused_edits_atomic() {
    use beamcraft_commands::worker::{
        CuttingLine, CuttingPlane, FabricatePart, FabricationEdit, HoleInput, fabricate_part_at,
    };
    use beamcraft_host::control::Control;
    use beamcraft_model::id::{ElementId, OpId};
    use steel::model::command::KeepSide;

    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let (native, hand) = (stores.ui(), stores.hand());
    for store in [&native, &hand] {
        two_plates(&cli, store);
    }
    let binary = support::worker_for(&cli);
    let worker = stores.root.join(binary.file_name().unwrap());
    std::fs::copy(binary, &worker).unwrap();
    assert!(!stores.root.join(cli.file_name().unwrap()).exists());
    let control = Control::new(None, Cancellation::default()).unwrap();
    let apply = |edit| {
        fabricate_part_at(
            &worker,
            FabricatePart {
                store: native.clone(),
                actor: None,
                target: ElementId::parse(A).unwrap(),
                edit,
            },
            &control,
        )
    };
    let authored = "019a7bf0-0000-7000-8000-00000000b001";
    let original = state(&cli, &native);
    let hole = HoleInput::PlateRectangle {
        corner_mm: [100.0, 100.0],
        dimensions_mm: [50.0, 30.0],
    };
    apply(FabricationEdit::AddHole(hole)).unwrap();
    ok(
        &cli,
        &[
            "add-hole",
            "--store",
            s(&hand),
            "--id",
            A,
            "--operation-id",
            authored,
            "--hole-rect",
            "100,100,50,30",
        ],
    );
    assert_eq!(state(&cli, &native), state(&cli, &hand));
    let parts = ok(&cli, &["inspect-elements", "--store", s(&native)]);
    let plate = at(&parts, &["plates"])
        .array()
        .unwrap()
        .iter()
        .find(|part| text(part, &["element_id"]) == A)
        .unwrap();
    let record = at(plate, &["hole_records"])
        .array()
        .unwrap()
        .first()
        .unwrap();
    let hole_id = OpId::parse(&text(record, &["operation_id"])).unwrap();
    let before = head(&cli, &native);
    assert!(apply(FabricationEdit::AddHole(hole)).is_err());
    assert_eq!(head(&cli, &native), before);
    apply(FabricationEdit::RemoveHole(hole_id)).unwrap();
    ok(
        &cli,
        &[
            "remove-hole",
            "--store",
            s(&hand),
            "--id",
            A,
            "--operation-id",
            authored,
        ],
    );
    assert_eq!(state(&cli, &native), original);

    let plane = CuttingPlane {
        point_mm: [500.0, 0.0, 0.0],
        normal: [1.0, 0.0, 0.0],
        keep: KeepSide::Positive,
    };
    apply(FabricationEdit::CutPlane(plane)).unwrap();
    ok(
        &cli,
        &[
            "cut-by-plane",
            "--store",
            s(&hand),
            "--id",
            A,
            "--operation-id",
            "019a7bf0-0000-7000-8000-00000000b002",
            "--point",
            "500,0,0",
            "--normal",
            "1,0,0",
            "--keep",
            "positive",
        ],
    );
    assert_eq!(state(&cli, &native), state(&cli, &hand));

    // The cut is found, offered and edited like an element (Apibim-com/BeamCraft#851): a mark on its face, Tab
    // offers it before its part, and the panel changes and removes it through the worker.
    {
        use beamcraft_engine::views::{PickCandidate, RecordKind, pick_candidates, record_marks};
        let snapshot = support::load_store(&native).unwrap();
        let a = ElementId::parse(A).unwrap();
        let marks = record_marks(&snapshot, &a);
        assert_eq!(marks.len(), 1, "{marks:?}");
        let (kind, ordinal, at) = marks[0];
        assert_eq!(kind, RecordKind::Plane);
        assert!((at[0] - 500.0).abs() < 1e-6, "{at:?}");
        let under = pick_candidates(
            &snapshot,
            None,
            [-1000.0, 250.0, 5.0],
            [1.0, 0.0, 0.0],
            SelectionFilter::ALL,
            &Default::default(),
            None,
            true,
        )
        .unwrap();
        assert_eq!(
            under,
            vec![
                PickCandidate::Record {
                    part: a,
                    kind,
                    ordinal
                },
                PickCandidate::Part(a),
                PickCandidate::Part(ElementId::parse(B).unwrap()),
            ]
        );
        let without = pick_candidates(
            &snapshot,
            None,
            [-1000.0, 250.0, 5.0],
            [1.0, 0.0, 0.0],
            SelectionFilter::ALL,
            &Default::default(),
            None,
            false,
        )
        .unwrap();
        assert_eq!(without.first(), Some(&PickCandidate::Part(a)));

        let part = beamcraft_commands::worker::part_details_at(
            &worker,
            &native.to_string_lossy(),
            a,
            &control,
        )
        .unwrap();
        let record = part.fabrication.iter().find(|r| r.is_cut()).unwrap();
        assert_eq!(record.ordinal, ordinal);
        let id = OpId::parse(&record.operation_id).unwrap();
        apply(FabricationEdit::UpdateCut {
            operation_id: id,
            plane: CuttingPlane {
                point_mm: [400.0, 0.0, 0.0],
                normal: [1.0, 0.0, 0.0],
                keep: KeepSide::Positive,
            },
        })
        .unwrap();
        ok(
            &cli,
            &[
                "update-cut",
                "--store",
                s(&hand),
                "--id",
                A,
                "--operation-id",
                "019a7bf0-0000-7000-8000-00000000b002",
                "--point",
                "400,0,0",
                "--normal",
                "1,0,0",
                "--keep",
                "positive",
            ],
        );
        assert_eq!(state(&cli, &native), state(&cli, &hand));
        apply(FabricationEdit::RemoveCut(id)).unwrap();
        ok(
            &cli,
            &[
                "remove-cut",
                "--store",
                s(&hand),
                "--id",
                A,
                "--operation-id",
                "019a7bf0-0000-7000-8000-00000000b002",
            ],
        );
        assert_eq!(state(&cli, &native), state(&cli, &hand));
        assert_eq!(state(&cli, &native), original);
    }

    // A chamfer along an edge, picked in the world and changed in the frame of the part.
    {
        use beamcraft_commands::worker::EdgeChamfer;
        const RECORD: &str = "019a7bf0-0000-7000-8000-00000000b004";
        let on_edge = |x: &str| format!("{x},0,10");
        let chamfer = EdgeChamfer {
            points_mm: [[100.0, 0.0, 10.0], [400.0, 0.0, 10.0]],
            first_face: None,
            shape: "straight".into(),
            distances_mm: [6.0, 4.0],
            ends: [("full".into(), 0.0), ("straight".into(), 0.0)],
        };
        apply(FabricationEdit::ChamferEdge(chamfer.clone())).unwrap();
        let (from, to) = (on_edge("100"), on_edge("400"));
        let mut by_cli = vec!["--store", s(&hand), "--id", A, "--operation-id", RECORD];
        by_cli.extend(["--from", &from, "--to", &to]);
        let first = ["--distance-x", "6", "--distance-y", "4"];
        let with = |command, more: &[&str]| {
            let mut args = vec![command];
            args.extend(&by_cli);
            args.extend(more);
            ok(&cli, &args);
        };
        let ends = ["--to-end", "straight"];
        with("chamfer-edge", &[&first[..], &ends[..]].concat());
        assert_eq!(state(&cli, &native), state(&cli, &hand));
        let store = native.to_string_lossy();
        let target = ElementId::parse(A).unwrap();
        let read = || {
            let part =
                beamcraft_commands::worker::part_details_at(&worker, &store, target, &control);
            part.unwrap().fabrication.into_iter().next().unwrap()
        };
        let record = read();
        assert!(record.kind == "chamfer" && record.is_cut() && record.plane.is_none());
        let shown = record.chamfer.unwrap();
        assert_eq!(shown.distances_mm, chamfer.distances_mm);
        assert_eq!(shown.ends, chamfer.ends);
        // What the panel shows, sent back with another shape and size, changes only those.
        let id = OpId::parse(&record.operation_id).unwrap();
        apply(FabricationEdit::UpdateChamfer {
            operation_id: id,
            chamfer: EdgeChamfer {
                shape: "round".into(),
                distances_mm: [5.0, 5.0],
                ..shown
            },
        })
        .unwrap();
        let round = ["--distance-x", "5", "--shape", "round"];
        with("update-chamfer", &[&round[..], &ends[..]].concat());
        assert_eq!(state(&cli, &native), state(&cli, &hand));
        assert_eq!(read().chamfer.unwrap().shape, "round");
        // A point off every edge is refused and nothing is written.
        let before = head(&cli, &native);
        let off = EdgeChamfer {
            points_mm: [[100.0, 50.0, 10.0], [400.0, 50.0, 10.0]],
            ..chamfer
        };
        assert!(apply(FabricationEdit::ChamferEdge(off)).is_err());
        assert_eq!(head(&cli, &native), before);
        apply(FabricationEdit::RemoveCut(id)).unwrap();
        ok(
            &cli,
            &[
                "remove-cut",
                "--store",
                s(&hand),
                "--id",
                A,
                "--operation-id",
                RECORD,
            ],
        );
        assert_eq!(state(&cli, &native), original);
    }

    // Plate B starts at X 3000: the window picks in world coordinates, the command stores
    // the part's own.
    let line = CuttingLine {
        point_a_mm: [3500.0, 0.0, 10.0],
        point_b_mm: [3500.0, 500.0, 10.0],
        axis: [0.0, 0.0, -1.0],
        remove_mm: [3900.0, 250.0, 1000.0],
    };
    fabricate_part_at(
        &worker,
        FabricatePart {
            store: native.clone(),
            actor: None,
            target: ElementId::parse(B).unwrap(),
            edit: FabricationEdit::CutLine(line),
        },
        &control,
    )
    .unwrap();
    // The same cut in B's own frame. The plane normal is (b - a) x axis = -X, so removing
    // the +X side keeps the positive half.
    ok(
        &cli,
        &[
            "cut-by-line",
            "--store",
            s(&hand),
            "--id",
            B,
            "--operation-id",
            "019a7bf0-0000-7000-8000-00000000b003",
            "--point-a",
            "500,0,10",
            "--point-b",
            "500,500,10",
            "--axis",
            "0,0,-1",
            "--keep",
            "positive",
        ],
    );
    assert_eq!(state(&cli, &native), state(&cli, &hand));
}

#[test]
fn the_window_binary_refuses_a_store_and_a_workspace_together() {
    let ui = env!("CARGO_BIN_EXE_beamcraft-ui");
    // Both a store and a workspace is a usage error (the workspace is the store).
    let output = Command::new(ui)
        .args(["--store", "S", "--workspace", "W"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stdout).contains("usage: beamcraft-ui"));
    // Without a model the window opens on the start page, so only refused combinations run
    // here: the start page's settings directory and an explicit author belong to different modes.
    // A config directory is now accepted with a store (it names the shortcuts file's directory),
    // but still refused for a metrics run, which has no window to read it in.
    for args in [
        ["--actor-id", "A", "--config-dir", "C"],
        ["--metrics", "1", "--config-dir", "C"],
    ] {
        let output = Command::new(ui).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn the_window_binary_refuses_a_file_store_root_before_any_window() {
    // Issue 616: an IFC file handed to `--store` is a caller error. The launch must fail
    // before any window opens — a window with an empty view and the reason buried in the
    // status bar reads as a successful launch. A regular file is refused as
    // INVALID_ARGUMENT with the `--source` hint, the CLI's own message.
    let ui = env!("CARGO_BIN_EXE_beamcraft-ui");
    let file = std::env::temp_dir().join(format!(
        "beamcraft-file-store-{}-{}.ifc",
        support::boot_nonce(),
        std::process::id()
    ));
    std::fs::write(&file, b"ISO-10303-21;").unwrap();
    let mut child = Command::new(ui)
        .args(["--store", file.to_str().unwrap()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // The fixed binary exits in milliseconds; the window of the broken one never exits, so
    // a deadline with a kill keeps this red run bounded instead of hanging the suite.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(status) => break status,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("--store FILE kept running: a window opened instead of failing fast");
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    let out = child.wait_with_output().unwrap();
    let body = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(status.code(), Some(2), "{body:?}");
    assert!(body.contains("INVALID_ARGUMENT"), "{body:?}");
    assert!(
        body.contains("the store root is a file and not a store"),
        "{body:?}"
    );
    // The `--source` exemption needs real IFC bytes, and the headless `--source --screenshot`
    // render is covered end to end by the screenshot suite; the gate itself is unit-tested.
    std::fs::remove_file(&file).unwrap();
}
