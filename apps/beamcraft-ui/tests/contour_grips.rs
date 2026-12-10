// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, MPL-2.0.

//! Compares typed contour and corner edits with public CLI commands.
//! Checks authored geometry, mesh identity, world bounds, revision pins and refusals.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_commands::edit::ContourEdit;
use beamcraft_commands::worker::{ChangedElement, EditContour, edit_contour_at, store_view_at};
use beamcraft_host::control::{Cancellation, Control};
use beamcraft_json::{Json, Limits};
use beamcraft_model::id::ElementId;
use beamcraft_ui::command;
use beamcraft_ui::edit::PlateContour;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use steel::model::command::{CornerStyle, CornerTreatment};

static NEXT: AtomicU64 = AtomicU64::new(0);

const ID: &str = "019a7bf0-0000-7000-8000-00000000c001";
const MEMBER: &str = "019a7bf0-0000-7000-8000-00000000c002";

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
            .join("v18-tests")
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

#[test]
fn beams_and_columns_show_the_plate_seam_at_crossing_and_face_contact() {
    for (kind, start, end) in [
        ("column", "0,0,0", "0,0,2500"),
        ("column", "0,0,10", "0,0,2500"),
        ("beam", "-210,0,5", "210,0,5"),
    ] {
        assert_plate_intersection_overlay(kind, start, end);
    }
}

fn assert_plate_intersection_overlay(kind: &str, start: &str, end: &str) {
    use beamcraft_engine::view_clipping::{ClipPlane, Clipping};
    use beamcraft_engine::{ElementKind, RenderMode, Representation};
    use beamcraft_ui::cut_plane::ClipGpu;
    use beamcraft_ui::render::{Gpu, Renderer, Uploaded, wait};

    let cli = cli().expect("built beamcraft CLI");
    let stores = Stores::new();
    let store = stores.ui();
    let root = s(&store);
    ok(
        &cli,
        &[
            "create-plate",
            "--store",
            root,
            "--contour",
            "0,0;0,-300;300,-300;300,0",
            "--orientation-xyzw",
            "0,0,-0.7071067811865475,0.7071067811865476",
            "--translation",
            "150,149.99999999999943,0",
            "--thickness",
            "10",
            "--corners",
            "0=round:25;1=round:25;2=round:25;3=round:25",
        ],
    );
    let profile = ok(
        &cli,
        &[
            "define-profile",
            "--store",
            root,
            "--family",
            "rhs",
            "--h",
            "100",
            "--b",
            "100",
            "--t",
            "4",
            "--r",
            "10",
        ],
    );
    let digest = text(&profile, &["definition", "digest"]);
    ok(
        &cli,
        &[
            "create-member",
            "--store",
            root,
            "--kind",
            kind,
            "--start",
            start,
            "--end",
            end,
            "--profile-digest",
            &digest,
        ],
    );
    if kind == "column" {
        // Distant members keep the scene's origin and depth range far from the zoomed-in joint.
        for x in [4000, 8000] {
            ok(
                &cli,
                &[
                    "create-member",
                    "--store",
                    root,
                    "--kind",
                    "column",
                    "--start",
                    &format!("{x},0,0"),
                    "--end",
                    &format!("{x},0,2500"),
                    "--profile-digest",
                    &digest,
                ],
            );
        }
    }

    let snapshot = beamcraft_ui::source::load_store_at(&support::worker_for(&cli), &store).unwrap();
    let scene = beamcraft_ui::scene::Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    assert!(
        !scene.intersections.is_empty(),
        "no joint segments for {kind} starting at {start}"
    );
    if kind == "column" {
        use beamcraft_engine::query::pick::{
            SnapContext, SnapCursor, SnapKind, SnapQuery, SnapSources, snap_intersection,
            snap_with_context,
        };

        let segments = beamcraft_engine::query::intersection::view_intersection_edges(
            &snapshot,
            Representation::Full,
            |_| true,
        );
        let cursor = SnapCursor::orthographic([50.0, -500.0, 10.0], [0.0, 1.0, 0.0], 1.0).unwrap();
        let point = snap_intersection(&segments, cursor, None, |_, _| true).unwrap();
        assert_eq!(point[0], 50.0);
        assert_eq!(point[2], 10.0);
        assert!(point[1] < 0.0, "the front of the joint wins: {point:?}");

        let edge_point = [0.0, -150.0, 10.0];
        let result = snap_with_context(
            &snapshot,
            &SnapQuery {
                point_mm: edge_point,
                radius_mm: 0.01,
                kinds: vec![SnapKind::Perpendicular],
                max_hits: 1,
            },
            &SnapContext {
                from: Some([0.0, -250.0, 10.0]),
                sources: SnapSources {
                    reference: false,
                    ..Default::default()
                },
                nearest: false,
                ..Default::default()
            },
        )
        .unwrap();
        let hit = result.candidates.first().expect("physical perpendicular");
        assert_eq!(hit.point_world_mm, edge_point);
        assert!(hit.feature_id.is_some());
    }
    assert!(
        beamcraft_engine::query::intersection::view_intersection_edges(
            &snapshot,
            Representation::Full,
            |element| element.kind == ElementKind::Plate,
        )
        .is_empty()
    );

    let stats = beamcraft_ui::stats::Stats::default();
    let gpu = pollster::block_on(Gpu::headless()).unwrap();
    let renderer =
        Renderer::with_samples(&gpu.adapter, &gpu.device, 822, 546, Some(1), &stats).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
    // Keep the camera close to the plate, even with a full-storey column above it.
    let [ox, oy, oz] = scene.origin_mm.map(|value| value as f32);
    let target = [-ox, -oy, 10.0 - oz];
    let (scene_target, extent) = scene.framing();
    let aspect = 822.0 / 546.0;
    let mut camera = beamcraft_ui::camera::Camera::new(target, extent, aspect).unwrap();
    camera
        .navigate([0.0; 2], [0.0; 2], (extent / 450.0).ln().max(0.0))
        .unwrap();
    let render = |view, clip: &ClipGpu| {
        let submission = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            RenderMode::Shaded,
            clip,
        );
        wait(&gpu.device, submission).unwrap();
        renderer.readback(&gpu.device, &gpu.queue).unwrap()
    };
    let pixels_with_seam = |view, clip: &ClipGpu| {
        render(view, clip)
            .0
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|&&pixel| pixel == [20, 31, 38, 255])
            .count()
    };
    let cut = Clipping {
        planes: vec![ClipPlane::new([0.0, 0.0, 60.0], [0.0, 0.0, 1.0]).unwrap()],
        area: None,
    };
    let cut = ClipGpu::of(&cut, scene.origin_mm);
    if kind == "column" {
        let mut panned = beamcraft_ui::camera::Camera::new(scene_target, extent, aspect).unwrap();
        panned.navigate([0.0, -0.3], [-2834.0, 381.0], 2.8).unwrap();
        let view = panned.view(aspect).unwrap();
        assert!(
            pixels_with_seam(view, &ClipGpu::none()) > 10,
            "panned view at {start}"
        );
        assert_eq!(pixels_with_seam(view, &cut), 0);

        for zoom_out in [0.0, 1.0, 2.0] {
            let mut camera = camera;
            camera.navigate([0.0; 2], [0.0; 2], -zoom_out).unwrap();
            let view = camera.view(aspect).unwrap();
            let (pixels, row_bytes) = render(view, &ClipGpu::none());
            let sample = |point: [f32; 3], ink| {
                let [x, y, _] = view.project([point[0] - ox, point[1] - oy, point[2] - oz]);
                let x = ((1.0 + x) * 411.0).floor() as usize;
                let y = ((1.0 - y) * 273.0).floor() as usize;
                (y.saturating_sub(1)..=y + 1).any(|row| {
                    (x.saturating_sub(1)..=x + 1).any(|col| {
                        pixels
                            .as_chunks::<4>()
                            .0
                            .get(row * (row_bytes as usize / 4) + col)
                            == Some(&ink)
                    })
                })
            };
            for d in [-24.0, -12.0, 0.0, 12.0, 24.0] {
                for point in [
                    [d, view.back[1].signum() * 50.0, 10.0],
                    [view.back[0].signum() * 50.0, d, 10.0],
                ] {
                    assert!(
                        sample(point, [20, 31, 38, 255]),
                        "missing seam at {point:?} and zoom {zoom_out}, column starting at {start}"
                    );
                }
            }
            if zoom_out <= 1.0 {
                // Here the projected upper and lower rims are several pixels apart.
                for d in [-90.0, 90.0] {
                    for point in [
                        [d, -view.back[1].signum() * 150.0, 0.0],
                        [-view.back[0].signum() * 150.0, d, 0.0],
                    ] {
                        assert!(
                            !sample(point, [34, 43, 50, 255]),
                            "rear rim at {point:?} and zoom {zoom_out}"
                        );
                    }
                }
            }
        }
    }
    for orbit in [[0.0, 0.0], [1.1, -0.25], [-0.8, 0.3]] {
        let mut camera = camera;
        camera.navigate(orbit, [0.0; 2], 0.0).unwrap();
        let view = camera.view(aspect).unwrap();
        let visible_pixels = pixels_with_seam(view, &ClipGpu::none());
        assert!(
            visible_pixels > 10,
            "{kind} starting at {start} at {orbit:?} has only {visible_pixels} seam pixels"
        );
        assert_eq!(pixels_with_seam(view, &cut), 0);
    }
}

/// The same pentagon in both stores, with a fixed id: two contours to edit, one through the
/// window's commit path and one by hand.
fn twin_plates(cli: &Path, stores: &Stores) {
    for store in [&stores.ui(), &stores.hand()] {
        ok(
            cli,
            &[
                "create-plate",
                "--store",
                s(store),
                "--contour",
                "0,0;1000,0;1200,300;600,500;0,400",
                "--thickness",
                "10",
                "--new-id",
                ID,
            ],
        );
    }
}

/// What the store holds about the plate: contour, corners, mesh digest and world bounds.
fn plate_state(cli: &Path, store: &Path) -> (Vec<[f64; 3]>, String, String, String) {
    let reply = ok(cli, &["inspect-elements", "--store", s(store)]);
    let plate = at(&reply, &["plates"])
        .array()
        .unwrap()
        .iter()
        .find(|p| text(p, &["element_id"]) == ID)
        .expect("the edited plate is in the reply")
        .clone();
    let contour = at(&plate, &["contour_points_mm"])
        .array()
        .unwrap()
        .iter()
        .map(|p| {
            let triple = p.array().unwrap();
            let value = |j: &Json| j.float().unwrap();
            let [x, y, z] = triple else {
                panic!("a contour point is a triple");
            };
            [value(x), value(y), value(z)]
        })
        .collect::<Vec<_>>();
    let bounds = at(&reply, &["snapshot", "elements"])
        .array()
        .unwrap()
        .iter()
        .find(|e| text(e, &["id"]) == ID)
        .map(|e| format!("{:?}{:?}", e.get("world_min_mm"), e.get("world_max_mm")))
        .unwrap_or_default();
    (
        contour,
        format!("{:?}", plate.get("corners")),
        text(&plate, &["mesh_digest"]),
        bounds,
    )
}

/// The head revision's id.
fn head(cli: &Path, store: &Path) -> String {
    text(
        &ok(cli, &["open-revision", "--store", s(store)]),
        &["revision_id"],
    )
}

/// Runs a worker edit pinned to the revision supplying the displayed contour.
fn commit_as_window(
    cli: &Path,
    store: &Path,
    edit: &ContourEdit,
) -> Result<ChangedElement, beamcraft_ui::tools::ToolError> {
    let worker = support::worker_for(cli);
    let control = Control::new(None, Cancellation::default()).unwrap();
    let view = store_view_at(&worker, s(store), false, Some(&control))?;
    let snapshot = beamcraft_engine::ViewSnapshot::from_bundle(
        &view.bundle,
        &beamcraft_engine::Limits::default(),
    )
    .unwrap();
    let request = EditContour {
        actor: None,
        store: store.to_owned(),
        id: ElementId::parse(ID).unwrap(),
        expected_manifest: Some(snapshot.pin().revision().to_string()),
        edit: edit.clone(),
    };
    Ok(edit_contour_at(&worker, request, &control)?)
}

#[test]
fn a_drag_commit_saves_what_the_same_hand_typed_command_saves() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    twin_plates(&cli, &stores);
    let before = plate_state(&cli, &stores.ui());
    let hand_before = plate_state(&cli, &stores.hand());
    assert_eq!(before, hand_before, "the twins start equal");

    let drag = ContourEdit::MoveVertex {
        vertex: 1,
        to: [900.0, 80.0],
    };
    let edited = commit_as_window(&cli, &stores.ui(), &drag).expect("the drag commits");
    let (code, _) = by_hand(
        &cli,
        &[
            "move-plate-vertex",
            "--store",
            s(&stores.hand()),
            "--id",
            ID,
            "--vertex",
            "1",
            "--to",
            "900,80",
        ],
    );
    assert_eq!(code, 0);

    assert_eq!(
        plate_state(&cli, &stores.ui()),
        plate_state(&cli, &stores.hand()),
        "the window's drag and the hand-typed command save the same result"
    );
    let sequence: u64 = text(
        &ok(&cli, &["open-revision", "--store", s(&stores.ui())]),
        &["sequence"],
    )
    .parse()
    .unwrap();
    assert_eq!(sequence, edited.revision.sequence, "one revision per drag");
    assert_ne!(
        before,
        plate_state(&cli, &stores.ui()),
        "the drag changed the plate"
    );
}

#[test]
fn an_edit_pinned_to_an_older_contour_is_refused_without_writing() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    twin_plates(&cli, &stores);
    let store = stores.ui();
    let worker = support::worker_for(&cli);
    let control = Control::new(None, Cancellation::default()).unwrap();
    let view = store_view_at(&worker, s(&store), false, Some(&control)).unwrap();
    let snapshot = beamcraft_engine::ViewSnapshot::from_bundle(
        &view.bundle,
        &beamcraft_engine::Limits::default(),
    )
    .unwrap();
    let request = EditContour {
        actor: None,
        store: store.clone(),
        id: ElementId::parse(ID).unwrap(),
        expected_manifest: Some(snapshot.pin().revision().to_string()),
        edit: ContourEdit::DeleteVertex { vertex: 1 },
    };
    ok(
        &cli,
        &[
            "move-plate-vertex",
            "--store",
            s(&store),
            "--id",
            ID,
            "--vertex",
            "1",
            "--to",
            "750,0",
        ],
    );
    let new_head = head(&cli, &store);
    let error = edit_contour_at(&worker, request, &control).unwrap_err();
    assert_eq!(error.code, beamcraft_model::ErrorCode::BaseRevisionMismatch);
    assert_eq!(head(&cli, &store), new_head);
}

#[test]
fn an_insert_and_a_delete_run_through_the_same_path() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    twin_plates(&cli, &stores);
    let insert = ContourEdit::InsertVertex {
        edge: 0,
        at: [500.0, 40.0],
    };
    commit_as_window(&cli, &stores.ui(), &insert).expect("the insert commits");
    let (contour, _, _, _) = plate_state(&cli, &stores.ui());
    assert_eq!(contour.len(), 6, "the insert added one vertex");
    assert_eq!(
        contour.get(1),
        Some(&[500.0, 40.0, 0.0]),
        "the inserted vertex sits after edge 0's second end"
    );
    // The inserted vertex sits at position 1; the hand-typed twin must match it.
    let (code, _) = by_hand(
        &cli,
        &[
            "insert-plate-vertex",
            "--store",
            s(&stores.hand()),
            "--id",
            ID,
            "--edge",
            "0",
            "--point",
            "500,40",
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(
        plate_state(&cli, &stores.ui()),
        plate_state(&cli, &stores.hand()),
        "the insert matches the hand-typed one"
    );

    let delete = ContourEdit::DeleteVertex { vertex: 1 };
    commit_as_window(&cli, &stores.ui(), &delete).expect("the delete commits");
    let (contour, _, _, _) = plate_state(&cli, &stores.ui());
    assert_eq!(contour.len(), 5, "the delete removed one vertex");
    assert!(
        !contour.contains(&[500.0, 40.0, 0.0]),
        "the deleted vertex is gone: {contour:?}"
    );
    let (code, _) = by_hand(
        &cli,
        &[
            "delete-plate-vertex",
            "--store",
            s(&stores.hand()),
            "--id",
            ID,
            "--vertex",
            "1",
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(
        plate_state(&cli, &stores.ui()),
        plate_state(&cli, &stores.hand()),
        "delete keeps the twins equal"
    );
}

#[test]
fn an_edge_line_drag_matches_the_hand_typed_move() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    twin_plates(&cli, &stores);
    // The drag grabbed at (1000,0) — vertex 1 — and released at (1120,-30): the delta is what
    // the line drag commits, both ends of edge 1 follow it.
    let drag = ContourEdit::MoveEdge {
        edge: 1,
        delta: [120.0, -30.0],
    };
    commit_as_window(&cli, &stores.ui(), &drag).expect("the edge drag commits");
    let (contour, _, _, _) = plate_state(&cli, &stores.ui());
    assert_eq!(
        contour.get(1),
        Some(&[1120.0, -30.0, 0.0]),
        "edge 1's first end moved by the delta"
    );
    assert_eq!(
        contour.get(2),
        Some(&[1320.0, 270.0, 0.0]),
        "edge 1's second end moved by the same delta"
    );
    assert_eq!(
        contour.first(),
        Some(&[0.0, 0.0, 0.0]),
        "the neighbouring edges' far ends stay put"
    );
    let (code, _) = by_hand(
        &cli,
        &[
            "move-plate-edge",
            "--store",
            s(&stores.hand()),
            "--id",
            ID,
            "--edge",
            "1",
            "--delta",
            "120,-30",
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(
        plate_state(&cli, &stores.ui()),
        plate_state(&cli, &stores.hand()),
        "the window's edge drag and the hand-typed command save the same result"
    );
}

#[test]
fn dragging_an_edge_through_the_opposite_edge_saves_the_flipped_plate() {
    let cli = cli().expect("built beamcraft CLI");
    let stores = Stores::new();
    for store in [&stores.ui(), &stores.hand()] {
        ok(
            &cli,
            &[
                "create-plate",
                "--store",
                s(store),
                "--contour",
                "0,0;1000,0;1000,600;0,600",
                "--thickness",
                "12",
                "--corners",
                "1=chamfer:90,40@2,-1",
                "--new-id",
                ID,
            ],
        );
    }
    let before = head(&cli, &stores.ui());
    let collapse = ContourEdit::MoveEdge {
        edge: 3,
        delta: [1000.0, 0.0],
    };
    assert!(commit_as_window(&cli, &stores.ui(), &collapse).is_err());
    assert_eq!(head(&cli, &stores.ui()), before);

    let flip = ContourEdit::MoveEdge {
        edge: 3,
        delta: [1600.0, 0.0],
    };
    commit_as_window(&cli, &stores.ui(), &flip).expect("the edge crosses and saves");
    ok(
        &cli,
        &[
            "move-plate-edge",
            "--store",
            s(&stores.hand()),
            "--id",
            ID,
            "--edge",
            "3",
            "--delta",
            "1600,0",
        ],
    );
    let flipped = plate_state(&cli, &stores.ui());
    assert_eq!(flipped, plate_state(&cli, &stores.hand()));
    assert_eq!(
        flipped.0,
        [
            [1600.0, 0.0, 0.0],
            [1600.0, 600.0, 0.0],
            [1000.0, 600.0, 0.0],
            [1000.0, 0.0, 0.0],
        ]
    );
    let details = command::element_details(&support::worker_for(&cli), &stores.ui(), ID)
        .expect("the flipped plate can be reopened");
    assert_eq!(
        details.contour.unwrap().corner_of(3).unwrap().components(),
        (CornerStyle::Chamfer, [40.0, 90.0], [2.0, -1.0])
    );
}

#[test]
fn a_three_vertex_delete_refuses_and_publishes_nothing() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    // A triangle in both stores: no vertex may leave it.
    for store in [&stores.ui(), &stores.hand()] {
        ok(
            &cli,
            &[
                "create-plate",
                "--store",
                s(store),
                "--contour",
                "0,0;800,0;400,500",
                "--thickness",
                "10",
                "--new-id",
                ID,
            ],
        );
    }
    let before = head(&cli, &stores.ui());
    let edit = ContourEdit::DeleteVertex { vertex: 0 };
    let error = commit_as_window(&cli, &stores.ui(), &edit)
        .expect_err("the CLI refuses the delete below three vertices");
    assert!(
        !error.message.is_empty(),
        "the refusal carries the engine's message"
    );
    assert_eq!(
        head(&cli, &stores.ui()),
        before,
        "a refused drag publishes no revision"
    );
}

#[test]
fn the_selection_carries_the_contour_and_the_placement() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    twin_plates(&cli, &stores);
    let info = command::element_info(&support::worker_for(&cli), &stores.ui(), ID).unwrap();
    let contour = info.contour.expect("a flat plate carries its contour");
    assert_eq!(contour.points.len(), 5);
    // The placement the reply reports maps the authored points back onto themselves.
    let placed = contour.placed_points();
    for (authored, world) in contour.points.iter().zip(placed.iter()) {
        assert_eq!(
            contour.local_point(*world),
            Some([authored[0], authored[1]]),
            "a drag mapping through the reported placement keeps the vertex in its plane"
        );
    }
    // A member: no contour, no grips.
    let profile = text(
        &ok(
            &cli,
            &[
                "define-profile",
                "--store",
                s(&stores.ui()),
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
            s(&stores.ui()),
            "--start",
            "0,0,0",
            "--end",
            "3000,0,0",
            "--profile-digest",
            &profile,
            "--new-id",
            MEMBER,
        ],
    );
    let member = command::element_info(&support::worker_for(&cli), &stores.ui(), MEMBER).unwrap();
    assert!(
        member.contour.is_none(),
        "a member carries no contour, so it gets no grips"
    );
}

#[test]
fn a_rotated_plate_still_maps_its_drag_onto_its_own_plane() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    ok(
        &cli,
        &[
            "create-plate",
            "--store",
            s(&stores.ui()),
            "--contour",
            "0,0;1000,0;1000,500;0,500",
            "--thickness",
            "10",
            "--orientation-xyzw",
            "0,0.3826834323650898,0,0.9238795325112867",
            "--new-id",
            ID,
        ],
    );
    let info = command::element_info(&support::worker_for(&cli), &stores.ui(), ID).unwrap();
    let contour: PlateContour = info
        .contour
        .expect("a rotated flat plate carries its contour");
    let placed = contour.placed_points();
    for (authored, world) in contour.points.iter().zip(placed.iter()) {
        assert_eq!(
            contour.local_point(*world),
            Some([authored[0], authored[1]]),
            "the drag of the rotated plate stays in its own plane"
        );
    }
}

#[test]
fn an_applied_corner_matches_the_hand_typed_command_and_the_selection_sees_it() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    twin_plates(&cli, &stores);
    let edit = ContourEdit::SetCorner {
        vertex: 0,
        treatment: Some(CornerTreatment::Chamfer {
            d1_mm: 100.0,
            d2_mm: 50.0,
        }),
    };
    commit_as_window(&cli, &stores.ui(), &edit).expect("the applied treatment commits");
    let (code, _) = by_hand(
        &cli,
        &[
            "set-plate-corner",
            "--store",
            s(&stores.hand()),
            "--id",
            ID,
            "--vertex",
            "0",
            "--corner",
            "chamfer:100,50",
        ],
    );
    assert_eq!(code, 0);
    let (_, corners, _, _) = plate_state(&cli, &stores.ui());
    assert!(
        corners.contains("chamfer"),
        "the applied treatment is in the saved corners: {corners}"
    );
    assert_eq!(
        plate_state(&cli, &stores.ui()),
        plate_state(&cli, &stores.hand()),
        "the applied form and the hand-typed command save the same result"
    );
    // The selection carries the treatment, prefilled for the next edit of that corner.
    let contour = command::element_info(&support::worker_for(&cli), &stores.ui(), ID)
        .unwrap()
        .contour
        .expect("the plate still carries its contour");
    assert_eq!(
        contour.corner_of(0),
        Some(CornerTreatment::Chamfer {
            d1_mm: 100.0,
            d2_mm: 50.0
        }),
        "the reply's corners round-trip into the editor's prefill"
    );

    let treatment = CornerTreatment::new(CornerStyle::Arc, [65.0, 0.0], [4.0, -2.0]);
    commit_as_window(
        &cli,
        &stores.ui(),
        &ContourEdit::SetCorner {
            vertex: 0,
            treatment,
        },
    )
    .unwrap();
    assert_eq!(
        by_hand(
            &cli,
            &[
                "set-plate-corner",
                "--store",
                s(&stores.hand()),
                "--id",
                ID,
                "--vertex",
                "0",
                "--corner",
                "arc:65@4,-2",
            ]
        )
        .0,
        0
    );
    let contour = command::element_info(&support::worker_for(&cli), &stores.ui(), ID)
        .unwrap()
        .contour
        .unwrap();
    assert_eq!(contour.corner_of(0), treatment);
    assert_eq!(
        plate_state(&cli, &stores.ui()),
        plate_state(&cli, &stores.hand())
    );

    // Sharp clears the treatment again, the same way by both paths.
    let sharp = ContourEdit::SetCorner {
        vertex: 0,
        treatment: None,
    };
    commit_as_window(&cli, &stores.ui(), &sharp).expect("the sharp commit clears");
    let (code, _) = by_hand(
        &cli,
        &[
            "set-plate-corner",
            "--store",
            s(&stores.hand()),
            "--id",
            ID,
            "--vertex",
            "0",
            "--corner",
            "sharp",
        ],
    );
    assert_eq!(code, 0);
    let (_, corners, _, _) = plate_state(&cli, &stores.ui());
    assert!(
        corners.contains("[]"),
        "the corner is sharp again: {corners}"
    );
    assert_eq!(
        plate_state(&cli, &stores.ui()),
        plate_state(&cli, &stores.hand()),
        "the clear keeps the twins equal"
    );
}

#[test]
fn a_non_positive_treatment_refuses_and_publishes_nothing() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    twin_plates(&cli, &stores);
    let before = head(&cli, &stores.ui());
    let edit = ContourEdit::SetCorner {
        vertex: 1,
        treatment: Some(CornerTreatment::Round { radius_mm: 0.0 }),
    };
    let error = commit_as_window(&cli, &stores.ui(), &edit)
        .expect_err("the CLI refuses a non-positive treatment");
    assert!(
        !error.message.is_empty(),
        "the refusal carries the engine's message"
    );
    assert_eq!(
        head(&cli, &stores.ui()),
        before,
        "a refused form publishes no revision"
    );
}

#[test]
fn a_straight_cut_on_an_inside_corner_leaves_the_plate_and_revision_intact() {
    let cli = cli().expect("built beamcraft CLI");
    let stores = Stores::new();
    let store = stores.ui();
    let root = s(&store);
    ok(
        &cli,
        &[
            "create-plate",
            "--store",
            root,
            "--new-id",
            ID,
            "--thickness",
            "10",
            "--contour",
            "0,0;300,0;300,100;100,100;100,300;0,300",
        ],
    );
    let original = plate_state(&cli, &store);
    let revision = head(&cli, &store);
    let error = commit_as_window(
        &cli,
        &store,
        &ContourEdit::SetCorner {
            vertex: 3,
            treatment: Some(CornerTreatment::Chamfer {
                d1_mm: 20.0,
                d2_mm: 20.0,
            }),
        },
    )
    .unwrap_err();
    assert!(error.message.contains("inside corner"), "{error:?}");
    let (code, reply) = by_hand(
        &cli,
        &[
            "update-element",
            "--store",
            root,
            "--id",
            ID,
            "--corners",
            "0=chamfer:20;3=chamfer:20",
        ],
    );
    assert_ne!(code, 0, "{reply:?}");
    assert!(format!("{reply:?}").contains("inside corner"), "{reply:?}");
    assert_eq!(head(&cli, &store), revision);
    assert_eq!(plate_state(&cli, &store), original);
}
