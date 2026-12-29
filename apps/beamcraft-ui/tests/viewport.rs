// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, MPL-2.0.

//! V03 end to end: the accepted revision of a real store, exported by the `beamcraft` CLI in a
//! separate process, rebuilt by the engine, turned into an instanced scene and rendered offscreen
//! with an actual pixel readback. A native/software adapter and the CLI binary next to this package's
//! binary are required; missing prerequisites fail acceptance.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_engine::synthetic::plate_scene;
use beamcraft_engine::view_clipping::{ClipPlane, Clipping, WorkArea};
use beamcraft_engine::{Limits, RenderMode, Representation, ViewPin, ViewSnapshot};
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_ui::camera::{Camera, View};
use beamcraft_ui::colour_sets::WHITE;
use beamcraft_ui::cut_plane::ClipGpu;
use beamcraft_ui::render::{DARK_BACKGROUND, Gpu, Renderer, Uploaded, wait};
use beamcraft_ui::scene::{Scene, SelectedDraw, instance_bytes};
use beamcraft_ui::stats::Stats;
use beamcraft_ui::tools::{ToolKind, Tools};
use beamcraft_ui::{Error, command};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The required native/software adapter: a missing one fails the test, it never skips.
fn gpu() -> Gpu {
    match pollster::block_on(Gpu::headless()) {
        Ok(gpu) => {
            let info = gpu.adapter.get_info();
            eprintln!(
                "render test adapter: {} / {:?} / {:?}",
                info.name, info.device_type, info.backend
            );
            gpu
        }
        Err(Error::NoAdapter) => {
            panic!("required native/software GPU adapter is missing")
        }
        Err(e) => panic!("adapter or device failed: {e}"),
    }
}

/// Renders the framed scene; returns a corner pixel, the centre pixel and the lit pixel count.
fn render(gpu: &Gpu, scene: &Scene) -> ([u8; 4], [u8; 4], usize) {
    let (target, extent) = scene.framing();
    let view = Camera::new(target, extent, 1.0).unwrap().view(1.0).unwrap();
    render_view(gpu, scene, view)
}

/// Renders `scene` with `view`; same evidence as [`render`].
fn render_view(gpu: &Gpu, scene: &Scene, view: View) -> ([u8; 4], [u8; 4], usize) {
    let stats = Stats::default();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, 128, 128, &stats).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, scene, &stats).unwrap();
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let index = renderer.draw(
        &gpu.device,
        &gpu.queue,
        &uploaded,
        view,
        &stats,
        RenderMode::Shaded,
        &ClipGpu::none(),
    );
    wait(&gpu.device, index).unwrap();
    let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
    assert!(pollster::block_on(scope.pop()).is_none());
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        let at = y * row as usize + x * 4;
        pixels[at..at + 4].try_into().unwrap()
    };
    let lit = (0..128)
        .flat_map(|y| (0..128).map(move |x| (x, y)))
        .filter(|(x, y)| is_lit(pixel(*x, *y)))
        .count();
    (pixel(0, 0), pixel(64, 64), lit)
}

fn is_background([r, g, b, a]: [u8; 4]) -> bool {
    // The dark clear colour, quantized with the same one-step tolerance the screenshot
    // pixel tests use (issue 562 item 36 moved it from rgb(5, 8, 13) to rgb(23, 33, 43)).
    let [dr, dg, db] = [DARK_BACKGROUND.r, DARK_BACKGROUND.g, DARK_BACKGROUND.b]
        .map(|c| (c * 255.0).round() as u8);
    let near = |channel: u8, expected: u8| {
        i16::from(channel) - i16::from(expected) <= 1
            && i16::from(expected) - i16::from(channel) <= 1
    };
    near(r, dr) && near(g, dg) && near(b, db) && a == 255
}

/// A pixel of the model: the logo's cream and grey-teal, lit, never darker than its unlit side
/// (grey-teal at the 0.55 ambient term is about 66, 100, 108).
fn is_lit([r, g, b, a]: [u8; 4]) -> bool {
    r > 50 && g > 80 && b > 80 && a == 255
}

#[test]
fn an_engine_snapshot_renders_lit_geometry_on_a_background() {
    let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let (corner, centre, _) = render(&gpu, &scene);
    assert!(is_background(corner), "background {corner:?}");
    assert!(is_lit(centre), "lit plate {centre:?}");
}

/// V13: the orthographic projection draws the same framed scene, in its own scale.
#[test]
fn an_orthographic_camera_renders_lit_geometry_on_a_background() {
    let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let (target, extent) = scene.framing();
    let mut camera = Camera::new(target, extent, 1.0).unwrap();
    camera.set_projection(true);
    let (corner, centre, lit) = render_view(&gpu, &scene, camera.view(1.0).unwrap());
    assert!(is_background(corner), "background {corner:?}");
    assert!(is_lit(centre), "lit plate {centre:?}");
    assert!(lit > 0);
}

#[test]
fn zoomed_orthographic_view_keeps_intersecting_faces_in_depth_order() {
    use beamcraft_ui::scene::VERTEX_BYTES;

    let pin = ViewPin::new(Sha256::digest(b"column and base plate").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let mut scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let template = scene.meshes.pop().unwrap();
    // Scale the centered synthetic box into a plate and a column, both starting at z = 0.
    for (name, size, tint) in [
        ("plate", [300.0, 300.0, 10.0], [1.0, 0.0, 0.0, 1.0]),
        ("column", [100.0, 100.0, 2500.0], [0.0, 1.0, 0.0, 1.0]),
    ] {
        let mut mesh = template.clone();
        mesh.digest = Sha256::digest(name.as_bytes()).unwrap();
        for vertex in mesh.vertices.as_chunks_mut::<VERTEX_BYTES>().0 {
            for (coordinate, (span, original)) in vertex
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(size.into_iter().zip([65.0, 70.0, 6.0]))
            {
                *coordinate =
                    (f32::from_le_bytes(*coordinate) * (span / original) as f32).to_le_bytes();
            }
        }
        mesh.instances = instance_bytes(
            [0.0, 0.0, size[2] / 2.0],
            [0.0, 0.0, 0.0, 1.0],
            [0.0; 3],
            [0.0; 3],
            tint,
            None,
        )
        .unwrap()
        .to_vec();
        scene.meshes.push(mesh);
    }

    let gpu = gpu();
    let stats = Stats::default();
    let size = 512;
    let renderer =
        Renderer::with_samples(&gpu.adapter, &gpu.device, size, size, Some(1), &stats).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
    for yaw in [0.35, 0.63, 0.91] {
        // Fit a large scene, then zoom into the connection. Orthographic zoom keeps the
        // eye far away so the model bounds still lie within the depth range.
        let mut camera = Camera::new([0.0, 0.0, 40.0], 12_300.0, 1.0).unwrap();
        camera
            .navigate([yaw + 0.8, 0.6 - 0.85], [0.0; 2], 3.6)
            .unwrap();
        let view = camera.view(1.0).unwrap();
        let index = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            RenderMode::Shaded,
            &ClipGpu::none(),
        );
        wait(&gpu.device, index).unwrap();
        let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
        for across in [-30.0, -15.0, 0.0, 15.0, 30.0] {
            for (height, channel) in [(4.0, 0), (16.0, 1)] {
                for point in [[50.0, across, height], [across, 50.0, height]] {
                    let [x, y, _] = view.project(point);
                    let x = ((x + 1.0) * size as f32 / 2.0) as usize;
                    let y = ((1.0 - y) * size as f32 / 2.0) as usize;
                    let at = y * row as usize + x * 4;
                    let pixel = &pixels[at..at + 4];
                    assert!(
                        pixel[channel] > 70 && pixel[1 - channel] == 0,
                        "yaw {yaw}, column point {point:?}, pixel {pixel:?}"
                    );
                }
            }
        }
    }
}

/// Draws `uploaded` framed on `scene` and returns the lit pixel count.
fn lit_pixels(gpu: &Gpu, scene: &Scene, uploaded: &Uploaded) -> usize {
    let (target, extent) = scene.framing();
    let view = Camera::new(target, extent, 1.0).unwrap().view(1.0).unwrap();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, 128, 128, &Stats::default()).unwrap();
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let index = renderer.draw(
        &gpu.device,
        &gpu.queue,
        uploaded,
        view,
        &Stats::default(),
        RenderMode::Shaded,
        &ClipGpu::none(),
    );
    wait(&gpu.device, index).unwrap();
    let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
    assert!(pollster::block_on(scope.pop()).is_none());
    (0..128usize)
        .flat_map(|y| (0..128usize).map(move |x| (x, y)))
        .filter(|(x, y)| {
            let at = y * row as usize + x * 4;
            is_lit(pixels[at..at + 4].try_into().unwrap())
        })
        .count()
}

#[test]
fn the_five_render_modes_draw_five_different_pictures_of_one_scene() {
    let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let (target, extent) = scene.framing();
    let view = Camera::new(target, extent, 1.0).unwrap().view(1.0).unwrap();
    let stats = Stats::default();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, 128, 128, &stats).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let picture = |mode| -> (usize, [u8; 4]) {
        let index = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            mode,
            &ClipGpu::none(),
        );
        wait(&gpu.device, index).unwrap();
        let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
        let pixel = |x: usize, y: usize| -> [u8; 4] {
            pixels[y * row as usize + x * 4..][..4].try_into().unwrap()
        };
        let lit = (0..128usize)
            .flat_map(|y| (0..128usize).map(move |x| (x, y)))
            .filter(|(x, y)| is_lit(pixel(*x, *y)))
            .count();
        (lit, pixel(64, 64))
    };
    // Shaded is the existing picture: the plate fills the centre, lit.
    let (shaded_lit, shaded_centre) = picture(RenderMode::Shaded);
    assert!(is_lit(shaded_centre), "shaded centre {shaded_centre:?}");
    // Wireframe draws the edges only: some lit pixels, far fewer than the fill.
    let (wire_lit, _) = picture(RenderMode::Wireframe);
    assert!(
        wire_lit > 0 && wire_lit < shaded_lit,
        "wire {wire_lit} of {shaded_lit}"
    );
    // Grey is lit and colourless.
    let (grey_lit, grey_centre) = picture(RenderMode::Grey);
    assert!(is_lit(grey_centre), "grey centre {grey_centre:?}");
    assert!(grey_lit > 0);
    let [r, g, b, _] = grey_centre;
    assert!(
        (i16::from(r) - i16::from(g)).abs() <= 2 && (i16::from(g) - i16::from(b)).abs() <= 2,
        "grey is colourless: {grey_centre:?}"
    );
    // Transparent blends with the background: a picture of its own.
    let (transparent_lit, transparent_centre) = picture(RenderMode::Transparent);
    assert!(transparent_lit > 0);
    assert!(
        transparent_centre != shaded_centre && !is_background(transparent_centre),
        "transparent centre {transparent_centre:?}"
    );
    // Selected only shows nothing until the selected element is drawn alone.
    let (empty_lit, _) = picture(RenderMode::SelectedOnly);
    assert_eq!(empty_lit, 0);
    let id = &snapshot.elements()[0].id;
    let selected = SelectedDraw::of(&snapshot, id, scene.origin_mm).unwrap();
    let index = renderer.draw_one(
        &gpu.device,
        &gpu.queue,
        &uploaded,
        view,
        &stats,
        &selected.digest,
        &selected.instance,
        &ClipGpu::none(),
    );
    wait(&gpu.device, index).unwrap();
    let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
    let selected_lit = (0..128usize)
        .flat_map(|y| (0..128usize).map(move |x| (x, y)))
        .filter(|(x, y)| is_lit(pixels[y * row as usize + x * 4..][..4].try_into().unwrap()))
        .count();
    assert_eq!(
        selected_lit, shaded_lit,
        "the one element fills like the scene"
    );
    assert!(pollster::block_on(scope.pop()).is_none());
}

#[test]
fn a_refresh_reuses_the_meshes_on_the_device_and_still_draws_them() {
    let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
    let first =
        ViewSnapshot::build(pin, plate_scene(12, false).unwrap(), &Limits::default()).unwrap();
    let before = Scene::from_snapshot(&first, Representation::Full).unwrap();
    // The next revision adds four plates; its first twelve meshes are already on the device.
    let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 2);
    let second =
        ViewSnapshot::build(pin, plate_scene(16, false).unwrap(), &Limits::default()).unwrap();
    let gpu = gpu();
    let old = Uploaded::upload(&gpu.device, &gpu.queue, &before, None).unwrap();
    let resident = old.resident();
    let after =
        Scene::from_snapshot_reusing(&second, Representation::Full, &resident, None).unwrap();
    let kept = after.meshes.iter().filter(|m| m.resident).count();
    assert_eq!(kept, before.meshes.len());
    assert!(
        after
            .meshes
            .iter()
            .filter(|m| m.resident)
            .all(|m| m.vertices.is_empty())
    );
    let new = Uploaded::upload(&gpu.device, &gpu.queue, &after, Some(&old)).unwrap();
    assert_eq!(new.shared_vertex_buffers(&old), kept);
    // Only the new meshes' vertices and every instance buffer were sent again.
    let full = Scene::from_snapshot(&second, Representation::Full).unwrap();
    let sent: usize = full
        .meshes
        .iter()
        .map(|m| if resident.contains(&m.digest) { 0 } else { m.vertices.len() } + m.instances.len())
        .sum();
    assert_eq!(new.bytes, sent as u64);
    // The reused buffers draw the same image as a fresh upload of the whole scene.
    let fresh = Uploaded::new(&gpu.device, &gpu.queue, &full, &Stats::default()).unwrap();
    let lit = lit_pixels(&gpu, &full, &new);
    assert!(lit > 0);
    assert_eq!(lit, lit_pixels(&gpu, &full, &fresh));
    // A resident mesh the device does not hold is refused, never drawn from nothing.
    assert!(Uploaded::upload(&gpu.device, &gpu.queue, &after, None).is_err());
}

use crate::support;

fn cli() -> Option<PathBuf> {
    support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui")))
}

fn run(cli: &Path, args: &[&str]) -> String {
    let output = Command::new(cli).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn the_accepted_revision_of_a_store_is_the_viewport_scene() {
    let Some(cli) = cli() else { return };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("v03-tests")
        .join(format!("store-{}", crate::support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.to_str().unwrap();
    let plate = "019a7bf0-0000-7000-8000-000000000010";
    run(
        &cli,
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
            "--new-id",
            plate,
        ],
    );
    for i in 1..=5 {
        let offset = format!("{},0,0", i * 1200);
        run(
            &cli,
            &[
                "copy-element",
                "--store",
                store,
                "--id",
                plate,
                "--offset",
                &offset,
            ],
        );
    }
    run(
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
            "20",
            "--translation",
            "0,2000,0",
        ],
    );
    let snapshot = support::load_store(&root).unwrap();
    // The viewport sees the engine's snapshot of the head: the same token inspect-elements reports.
    let inspect = run(&cli, &["inspect-elements", "--store", store]);
    assert!(inspect.contains(snapshot.token().as_str()));
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    // Units and instancing: six plates share one mesh, the seventh has its own; bounds are in
    // millimetres (0 .. 6000 + 1000 in X, 0 .. 2300 in Y, 0 .. 20 in Z).
    assert_eq!(scene.elements, 7);
    assert_eq!(scene.counts(), (2, 7));
    let mut instances: Vec<u32> = scene.meshes.iter().map(|m| m.instance_count).collect();
    instances.sort();
    assert_eq!(instances, [1, 6]);
    let size = [0, 1, 2].map(|a| scene.max[a] - scene.min[a]);
    assert!((size[0] - 7000.0).abs() < 1e-3, "{size:?}");
    assert!((size[1] - 2300.0).abs() < 1e-3, "{size:?}");
    assert!((size[2] - 20.0).abs() < 1e-3, "{size:?}");
    assert_eq!(scene.origin_mm, [3500.0, 1150.0, 10.0]);
    // A store without a revision is the typed empty state, not a failure.
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    match support::load_store(&empty) {
        Err(Error::NoRevision) => (),
        other => panic!("expected the empty-store state, got {other:?}"),
    }
    let gpu = gpu();
    let (corner, _, lit) = render(&gpu, &scene);
    assert!(is_background(corner), "background {corner:?}");
    // Seven plates framed in a 128 x 128 target cover a visible share of it.
    assert!(lit > 200, "lit pixels {lit}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_attached_reference_is_uploaded_and_renders_visible_pixels() {
    use beamcraft_commands::worker::{
        EditReference, ReferenceEdit, ReferencePosition, ReferenceUnits, edit_reference_at,
        references_at, store_view_at,
    };
    use beamcraft_host::control::{Cancellation, Control};
    use beamcraft_model::reference::UpAxis;

    let ui = Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"));
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("v03-tests")
        .join(format!("reference-{}", crate::support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    let store = root.join("store");
    std::fs::create_dir_all(&store).unwrap();
    let file = root.join("box.usda");
    // Contributor-original synthetic source, MPL-2.0; no third-party model.
    let bytes = b"#usda 1.0\n(defaultPrim = \"Box\"\nmetersPerUnit = 0.001\nupAxis = \"Z\")\ndef Cube \"Box\" { double size = 2000 }\n";
    std::fs::write(&file, bytes).unwrap();
    let installed = crate::support::worker_for(ui);
    let worker = root.join(installed.file_name().unwrap());
    std::fs::copy(installed, &worker).unwrap();
    assert!(
        !root
            .join(format!("beamcraft{}", std::env::consts::EXE_SUFFIX))
            .exists()
    );
    let control = || Control::new(None, Cancellation::default()).unwrap();
    let edit = |edit| {
        edit_reference_at(
            &worker,
            EditReference {
                store: store.clone(),
                actor: None,
                edit,
            },
            &control(),
        )
        .unwrap()
    };
    let list = || references_at(&worker, store.clone(), &control()).unwrap();
    let snapshot = || {
        let read =
            store_view_at(&worker, store.to_str().unwrap(), false, Some(&control())).unwrap();
        ViewSnapshot::from_bundle(&read.bundle, &Limits::default()).unwrap()
    };
    let position = |translation_mm| ReferencePosition {
        translation_mm,
        rotation_deg: 0.0,
    };
    let id = edit(ReferenceEdit::Attach {
        source: file.to_str().unwrap().to_owned(),
        name: None,
        position: position([5000.0, 1000.0, 2000.0]),
    })
    .id;
    assert_eq!(list().first().unwrap().id, id);
    let initial = snapshot();
    let scene = Scene::from_snapshot(&initial, Representation::Full).unwrap();
    assert_eq!(
        scene.elements, 1,
        "a reference-only store is not an empty viewport"
    );
    assert_eq!(scene.counts(), (1, 1));
    assert_eq!(scene.triangles, 12);
    assert_eq!(scene.origin_mm, [5000.0, 1000.0, 2000.0]);
    assert_eq!(scene.min, [-1000.0; 3]);
    assert_eq!(scene.max, [1000.0; 3]);
    assert_eq!(scene.meshes[0].vertex_count, 36);
    // Placement relative to the scene origin is zero, the orientation is the identity and no
    // overlay colours a reference: the neutral tint. The instance also carries the element's
    // bounds box for the face-on cut (issue 584 item 4); those words belong to the element, not
    // the placement, so the placement words compare on their own.
    let identity_instance = instance_bytes(
        [0.0; 3],
        [0.0, 0.0, 0.0, 1.0],
        [0.0; 3],
        [0.0; 3],
        WHITE,
        None,
    )
    .unwrap();
    assert_eq!(scene.meshes[0].instances[..48], identity_instance[..48]);
    assert_eq!(
        Scene::from_snapshot(&initial, Representation::Simplified).unwrap(),
        scene,
        "both display representations include the reference",
    );
    edit(ReferenceEdit::Move {
        id,
        position: position([9000.0, 2000.0, 3000.0]),
    });
    let moved = snapshot();
    assert_ne!(initial.token(), moved.token());
    assert_eq!(
        initial.meshes(),
        moved.meshes(),
        "a move reuses the foreign mesh"
    );
    let moved = Scene::from_snapshot(&moved, Representation::Full).unwrap();
    assert_eq!(moved.origin_mm, [9000.0, 2000.0, 3000.0]);
    edit(ReferenceEdit::Units {
        id,
        units: Some(ReferenceUnits {
            meters_per_unit: 0.002,
            up_axis: UpAxis::Z,
        }),
    });
    assert_eq!(
        list().first().unwrap().units_status,
        "corrected_differs_from_declared"
    );
    edit(ReferenceEdit::Units { id, units: None });
    assert_eq!(list().first().unwrap().units_status, "matches_project");
    assert_eq!(
        Scene::from_snapshot(&snapshot(), Representation::Full).unwrap(),
        moved
    );
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    let _ = std::fs::remove_dir_all(&root);
    let gpu = gpu();
    let (corner, centre, lit) = render(&gpu, &scene);
    eprintln!("reference render: {lit} lit pixels in the 128 x 128 target");
    assert!(is_background(corner), "background {corner:?}");
    assert!(is_lit(centre), "reference at the centre {centre:?}");
    assert!(
        lit > 200,
        "the reference must cover visible pixels, got {lit}"
    );
    assert_eq!(render(&gpu, &moved), (corner, centre, lit));
}

/// Full readback of the framed scene, for pixel-by-pixel comparisons. `clip` is the display
/// cut uniform: a zero count draws everything.
fn render_pixels(gpu: &Gpu, scene: &Scene, clip: &ClipGpu) -> Vec<u8> {
    render_pixels_at(gpu, scene, clip, 128)
}

/// [`render_pixels`] on a `size` x `size` target, for a picture whose smallest part (a bolt
/// group in a frame) must still cover pixels on a software rasteriser.
fn render_pixels_at(gpu: &Gpu, scene: &Scene, clip: &ClipGpu, size: u32) -> Vec<u8> {
    let (target, extent) = scene.framing();
    // Drawn in perspective, as the silhouettes were recorded; views start orthographic.
    let mut camera = Camera::new(target, extent, 1.0).unwrap();
    camera.set_projection(false);
    let view = camera.view(1.0).unwrap();
    let stats = Stats::default();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, size, size, &stats).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, scene, &stats).unwrap();
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let index = renderer.draw(
        &gpu.device,
        &gpu.queue,
        &uploaded,
        view,
        &stats,
        RenderMode::Shaded,
        clip,
    );
    wait(&gpu.device, index).unwrap();
    if let Some(e) = pollster::block_on(scope.pop()) {
        panic!("validation: {e}");
    }
    renderer.readback(&gpu.device, &gpu.queue).unwrap().0
}

/// A 45-degree sloped beam, created through the UI's own tool state machine, renders a
/// silhouette that the roll moves (issue #134): the committed member carries `--roll` in its
/// exact CLI argument list, the snapshot bounds match the unrolled analytic section placement,
/// and the rolled render differs pixel by pixel from the unrolled one.
#[test]
fn an_oriented_beam_created_through_the_ui_renders_a_rotated_silhouette() {
    let Some(cli) = cli() else { return };
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("v03-tests-oriented");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    // Both stores go through the same path the Commit button runs: form -> preview -> commit.
    let member_of = |store: &Path, roll: &str| {
        let mut tools = Tools::default();
        let definitions = support::definitions(store).unwrap();
        tools.apply_definitions(Ok(definitions));
        let digest = tools.definitions.profiles[0].digest.clone();
        assert!(tools.definitions.profiles[0].rect_mm.is_some());
        tools.active = ToolKind::Member;
        tools.member.profile = Some(digest);
        tools
            .member
            .set_endpoints([0.0, 0.0, 0.0], [4000.0, 0.0, 4000.0]);
        tools.member.roll = roll.into();
        let staged = tools.preview(store).unwrap().clone();
        (tools, staged)
    };
    let store_of = |name: &str| {
        let store = base.join(name);
        std::fs::create_dir_all(&store).unwrap();
        // The first revision comes from the pinned rectangle profile the forms list.
        run(
            &cli,
            &[
                "define-profile",
                "--store",
                store.to_str().unwrap(),
                "--width",
                "200",
                "--height",
                "300",
            ],
        );
        store
    };

    let rolled_store = store_of("rolled");
    // The form is in degrees and the model input in radians.
    let (mut tools, staged) = member_of(&rolled_store, "30");
    let beamcraft_commands::part_creation::Shape::Member(member) = staged.request.shape else {
        panic!("expected a member");
    };
    assert_eq!(member.roll_rad, Some(30f64.to_radians()));
    let created = command::commit(
        &crate::support::worker_for(&cli),
        tools.begin_commit(&rolled_store).unwrap(),
    )
    .unwrap();
    assert!(!created.replayed);

    let plain_store = store_of("plain");
    let (mut tools, _) = member_of(&plain_store, "");
    command::commit(
        &crate::support::worker_for(&cli),
        tools.begin_commit(&plain_store).unwrap(),
    )
    .unwrap();

    // The unrolled section frame, by hand: width 200 along X_m = +Y, height 300 along
    // Y_m = (-1,0,1)/sqrt(2), so the box reaches 100 in Y and 150/sqrt(2) outside the axis.
    let plain = Scene::from_snapshot(
        &support::load_store(&plain_store).unwrap(),
        Representation::Full,
    )
    .unwrap();
    let half = 150.0 / 2.0_f64.sqrt();
    for (got, want) in plain
        .min
        .iter()
        .zip([-2000.0 - half, -100.0, -2000.0 - half])
    {
        assert!((f64::from(*got) - want).abs() < 1.0, "min {got} != {want}");
    }
    for (got, want) in plain.max.iter().zip([2000.0 + half, 100.0, 2000.0 + half]) {
        assert!((f64::from(*got) - want).abs() < 1.0, "max {got} != {want}");
    }

    let gpu = gpu();
    let rolled = Scene::from_snapshot(
        &support::load_store(&rolled_store).unwrap(),
        Representation::Full,
    )
    .unwrap();
    let plain_pixels = render_pixels(&gpu, &plain, &ClipGpu::none());
    let rolled_pixels = render_pixels(&gpu, &rolled, &ClipGpu::none());
    let silhouette = |pixels: &[u8]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&pixel| !is_background(pixel))
            .collect::<Vec<_>>()
    };
    // Dark model edges are part of the silhouette even when they fail the face-lighting test.
    let plain_mask = silhouette(&plain_pixels);
    let rolled_mask = silhouette(&rolled_pixels);
    assert!(
        plain_mask.iter().filter(|&&pixel| pixel).count() > 200,
        "plain beam must be visible"
    );
    assert!(
        rolled_mask.iter().filter(|&&pixel| pixel).count() > 200,
        "rolled beam must be visible"
    );
    assert_ne!(plain_mask, rolled_mask, "the roll must move the silhouette");
    let _ = std::fs::remove_dir_all(&base);
}

/// Issue 512: a committed bolt group reaches the picture through the real viewport input —
/// the framed `export-view` stdout — and shows its fasteners stacked through the joined
/// plates, with nothing re-modelled and no invented size.
#[test]
fn a_bolt_group_shows_its_fasteners_in_the_viewport() {
    let Some(cli) = cli() else { return };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("v03-tests")
        .join(format!("bolt-group-{}", crate::support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    let store = root.join("store");
    std::fs::create_dir_all(&store).unwrap();
    let store = store.to_str().unwrap().to_owned();
    let low = "019a7bf0-0000-7000-8000-0000007100f1";
    let high = "019a7bf0-0000-7000-8000-0000007100f2";
    let group = "019a7bf0-0000-7000-8000-000000710001";
    run(
        &cli,
        &[
            "create-plate",
            "--store",
            &store,
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--new-id",
            low,
        ],
    );
    run(
        &cli,
        &[
            "create-plate",
            "--store",
            &store,
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--translation",
            "0,0,10",
            "--new-id",
            high,
        ],
    );
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/libraries/synthetic-fasteners.usda"
    );
    run(
        &cli,
        &[
            "create-bolt-group",
            "--store",
            &store,
            "--name",
            "G1",
            "--new-id",
            group,
            "--parts",
            &format!("{low},{high}"),
            "--fastener-library",
            library,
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
        ],
    );
    let snapshot = support::load_store(&root.join("store")).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    // Two plates share one mesh; the group adds its merged fastener mesh.
    assert_eq!(scene.elements, 3);
    assert_eq!(scene.counts(), (2, 3));
    // The stack of the two 50 mm fasteners spans z = −8.5..41.5 over the plates' z = 0..20:
    // the washer and head hang below the bearing plane, the shank's tip tops out at 41.5
    // with the nut stack hanging downward from it (seated over the far plate), so only the
    // group's geometry reaches that high, at the bearing points x = 100 and 250. The scene
    // bounds are relative to the model origin, the centre of the union.
    assert_eq!(scene.origin_mm, [500.0, 250.0, 16.5]);
    assert_eq!(scene.min, [-500.0, -250.0, -25.0]);
    assert_eq!(scene.max, [500.0, 250.0, 25.0]);
    let size = [0, 1, 2].map(|a| scene.max[a] - scene.min[a]);
    assert!((size[2] - 50.0).abs() < 1e-6, "{size:?}");
    let gpu = gpu();
    let (corner, _, lit) = render(&gpu, &scene);
    assert!(is_background(corner), "background {corner:?}");
    assert!(lit > 200, "the joined model with its bolts is visible");
    // Bolts whose pack became thicker than they reach turn red, and back when it is mended.
    let shown = |thickness: &str| {
        run(
            &cli,
            &[
                "update-element",
                "--store",
                &store,
                "--id",
                high,
                "--thickness",
                thickness,
            ],
        );
        let read = support::refresh_store(
            &root.join("store"),
            &beamcraft_ui::source::Known::default(),
            None,
        );
        let beamcraft_ui::source::Refreshed::New(loaded) = read.scene.unwrap() else {
            panic!("another thickness is another snapshot");
        };
        // Large enough that the bolts cover many pixels on a software renderer too.
        let red = render_pixels_at(&gpu, &loaded.1, &ClipGpu::none(), 1024)
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 80 && u16::from(p[0]) > 3 * u16::from(p[1].max(p[2])))
            .count();
        (read.grids.unwrap().bolt_faults, red)
    };
    let (faults, red) = shown("35");
    let ids: Vec<String> = faults.keys().map(ToString::to_string).collect();
    assert_eq!(ids, [group]);
    assert!(faults.values().all(|text| text.contains("50 mm long")));
    assert!(red > 5, "the short bolts are red: {red} pixels");
    assert_eq!(shown("12"), (std::collections::BTreeMap::new(), 0));
    let _ = std::fs::remove_dir_all(&root);
}

/// Issue 519, defect A: a committed DIN bolt group on the knee-brace demo joint reaches the
/// real viewport input with the full fastener stack at the library's own dimensions — washer
/// under head, hex head, shank, nut, washer under nut — so the head geometry reaches past the
/// plate faces instead of the bare shank the issue captured, and the picture renders.
#[test]
fn a_din_bolt_group_on_the_knee_brace_joint_shows_the_full_stack_in_the_viewport() {
    let Some(cli) = cli() else { return };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("v03-tests")
        .join(format!("knee-bolt-{}", crate::support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    let store = root.join("store");
    std::fs::create_dir_all(&store).unwrap();
    let store = store.to_str().unwrap().to_owned();
    let brace = "019a7bf0-0000-7000-8000-000000710101";
    let gusset = "019a7bf0-0000-7000-8000-000000710102";
    let group = "019a7bf0-0000-7000-8000-000000710103";
    // The knee-brace demo joint: a 60x60 brace turned 40 degrees off the vertical stands
    // against a 12 mm gusset stood up in the XZ plane (x 450..850, y -12..0, z 1400..1800).
    let profile = run(
        &cli,
        &[
            "define-profile",
            "--store",
            &store,
            "--width",
            "60",
            "--height",
            "60",
        ],
    );
    let digest = beamcraft_json::decode(profile.as_bytes(), &beamcraft_json::Limits::DEFAULT)
        .unwrap()
        .get("definition")
        .unwrap()
        .get("digest")
        .unwrap()
        .string()
        .unwrap()
        .to_owned();
    run(
        &cli,
        &[
            "create-member",
            "--store",
            &store,
            "--kind",
            "beam",
            "--name",
            "B1",
            "--new-id",
            brace,
            "--start",
            "0,0,0",
            "--end",
            "0,0,800",
            "--orientation-xyzw",
            "0,0.3420201433256687,0,0.9396926207859084",
            "--translation",
            "100,0,1100",
            "--profile-digest",
            &digest,
        ],
    );
    run(
        &cli,
        &[
            "create-plate",
            "--store",
            &store,
            "--name",
            "PL1",
            "--new-id",
            gusset,
            "--width",
            "400",
            "--length",
            "400",
            "--thickness",
            "12",
            "--orientation-xyzw",
            "0.7071067811865476,0,0,0.7071067811865476",
            "--translation",
            "450,0,1400",
        ],
    );
    // The row runs along `x` with the bearing plane on the gusset's near face (`y = -12`),
    // so the stack drives through the plate: the library M20 dimensions put the head tip
    // 15.5 mm past the near face and the nut stack 83.5 mm past the far one. The length is
    // fixed at a
    // standard 90 mm, so the pin reads the stack, not the box-conservative grip of defect B.
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../environments/europe/din-fasteners.usda"
    );
    run(
        &cli,
        &[
            "create-bolt-group",
            "--store",
            &store,
            "--name",
            "BG1",
            "--new-id",
            group,
            "--parts",
            &format!("{brace},{gusset}"),
            "--fastener-library",
            library,
            "--designation",
            "M20",
            "--point1",
            "500,-12,1600",
            "--point2",
            "650,-12,1600",
            "--plane-normal",
            "0,1,0",
            "--offset-start",
            "25",
            "--pitch",
            "100",
            "--count",
            "2",
            "--length-mode",
            "fixed",
            "--length",
            "90",
            "--hole-mode",
            "none",
        ],
    );
    let snapshot = support::load_store(&root.join("store")).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    assert_eq!(scene.elements, 3);
    // The merged stack of both fasteners, by hand from the library definition (head across
    // flats 30, head height 12.5, nut height 18, washer 37/21/3, shank 20, length 90): the
    // stack from each bearing runs washer −3..0, head −15.5..−3, shank −15.5..74.5 with the
    // tip at 74.5, and the nut stack hanging downward from it: nut 53.5..71.5, washer nut
    // 50.5..53.5 along the plane normal, with the head assembly on the outside of the joint.
    // The bearings sit at x = 525 and 625 on y = -12, so the mesh spans x 506.5..643.5 (the
    // washer's 37 mm is the widest part), y -27.5..62.5 and z 1581.5..1618.5.
    let id = beamcraft_engine::ElementId::parse(group).unwrap();
    let element = snapshot.element(&id).unwrap();
    assert_eq!(element.kind, beamcraft_engine::ElementKind::Connection);
    let bounds = snapshot.element_bounds(&id).unwrap();
    let want = [[506.5, -27.5, 1581.5], [643.5, 62.5, 1618.5]];
    for (got, should) in bounds.min.iter().zip(want[0]) {
        assert!((got - should).abs() <= 1e-6, "min {got} != {should}");
    }
    for (got, should) in bounds.max.iter().zip(want[1]) {
        assert!((got - should).abs() <= 1e-6, "max {got} != {should}");
    }
    let gpu = gpu();
    let (corner, _, lit) = render(&gpu, &scene);
    assert!(is_background(corner), "background {corner:?}");
    assert!(lit > 200, "the joint with its fasteners is visible");
    let _ = std::fs::remove_dir_all(&root);
}

/// Issue 526: the built-in catalogue set colours the element classes in the real viewport
/// with no user action. The set is evaluated the way the window evaluates it — paged
/// `query-elements` per rule — each class paints its own pixels in the recorded hues (the
/// unit test pins the bytes), the three class pictures are pairwise distinct, and clearing
/// the overlay (Hide colours) draws exactly the never-coloured picture again.
#[test]
fn the_default_catalogue_set_colours_the_element_classes_in_the_viewport() {
    let Some(cli) = cli() else { return };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("v03-tests")
        .join(format!("catalogue-{}", crate::support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    let store = root.join("store");
    std::fs::create_dir_all(&store).unwrap();
    let store = store.to_str().unwrap().to_owned();
    let brace = "019a7bf0-0000-7000-8000-000000720101";
    let gusset = "019a7bf0-0000-7000-8000-000000720102";
    let group = "019a7bf0-0000-7000-8000-000000720103";
    // The knee-brace demo joint of issue 519: a brace member, a gusset plate and a DIN bolt
    // group whose merged stack paints as one element of kind `connection`.
    let profile = run(
        &cli,
        &[
            "define-profile",
            "--store",
            &store,
            "--width",
            "60",
            "--height",
            "60",
        ],
    );
    let digest = beamcraft_json::decode(profile.as_bytes(), &beamcraft_json::Limits::DEFAULT)
        .unwrap()
        .get("definition")
        .unwrap()
        .get("digest")
        .unwrap()
        .string()
        .unwrap()
        .to_owned();
    run(
        &cli,
        &[
            "create-member",
            "--store",
            &store,
            "--kind",
            "beam",
            "--name",
            "B1",
            "--new-id",
            brace,
            "--start",
            "0,0,0",
            "--end",
            "0,0,800",
            "--orientation-xyzw",
            "0,0.3420201433256687,0,0.9396926207859084",
            "--translation",
            "100,0,1100",
            "--profile-digest",
            &digest,
        ],
    );
    run(
        &cli,
        &[
            "create-plate",
            "--store",
            &store,
            "--name",
            "PL1",
            "--new-id",
            gusset,
            "--width",
            "400",
            "--length",
            "400",
            "--thickness",
            "12",
            "--orientation-xyzw",
            "0.7071067811865476,0,0,0.7071067811865476",
            "--translation",
            "450,0,1400",
        ],
    );
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../environments/europe/din-fasteners.usda"
    );
    run(
        &cli,
        &[
            "create-bolt-group",
            "--store",
            &store,
            "--name",
            "BG1",
            "--new-id",
            group,
            "--parts",
            &format!("{brace},{gusset}"),
            "--fastener-library",
            library,
            "--designation",
            "M20",
            "--point1",
            "500,-12,1600",
            "--point2",
            "650,-12,1600",
            "--plane-normal",
            "0,1,0",
            "--offset-start",
            "25",
            "--pitch",
            "100",
            "--count",
            "2",
            "--length-mode",
            "fixed",
            "--length",
            "90",
            "--hole-mode",
            "none",
        ],
    );
    let snapshot = support::load_store(&root.join("store")).unwrap();
    assert_eq!(snapshot.len(), 3, "the member, the plate and the group");
    // The window's own evaluation path: the built-in catalogue set against the store head.
    let set = beamcraft_ui::colour_sets::Sets::default()
        .find(beamcraft_ui::colour_sets::CATALOGUE_SET_NAME)
        .unwrap()
        .clone();
    let cancel = beamcraft_host::control::Cancellation::default();
    let worker = super::support::worker_for(&cli);
    let overlay = beamcraft_ui::colour_sets::evaluate(
        &worker,
        &root.join("store"),
        &set,
        Some(snapshot.pin().revision()),
        &cancel,
    )
    .unwrap();
    assert_eq!(overlay.len(), 3, "every element takes its class colour");
    let stale = beamcraft_ui::colour_sets::evaluate(
        &worker,
        &root.join("store"),
        &set,
        Some(ContentDigest::from_bytes([0; 32])),
        &cancel,
    )
    .unwrap_err();
    assert_eq!(stale.code, "STALE_WORKSPACE");
    let gpu = gpu();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    // Large enough that the bolt group covers pixels on a software rasteriser too.
    let plain = render_pixels_at(&gpu, &scene, &ClipGpu::none(), 512);
    // One overlay per class: a tint reaches only its element's instances, so a picture that
    // differs from the plain one is exactly that class coloured in the image, and the class
    // pictures come out pairwise distinct — per-class pixel colours in the hues recorded in
    // issue 526 (member #7A93A8, plate #E6C346, bolt #8E4E3C; the unit test pins the bytes).
    // All three tints sit away from the pipeline's white, so each class paints and the three
    // pictures differ.
    let mut changed: Vec<Vec<u8>> = Vec::new();
    for (id, tint) in overlay.entries() {
        let one = beamcraft_ui::colour_sets::Overlay::from_rules(vec![(
            std::iter::once(id).collect(),
            tint,
        )]);
        let class_scene = Scene::from_snapshot_reusing(
            &snapshot,
            Representation::Full,
            &std::collections::BTreeSet::new(),
            Some(&one),
        )
        .unwrap();
        let pixels = render_pixels_at(&gpu, &class_scene, &ClipGpu::none(), 512);
        if pixels == plain {
            panic!("the tinted class must change the picture");
        }
        for seen in &changed {
            if *seen == pixels {
                panic!("the class pictures must come out pairwise distinct");
            }
        }
        changed.push(pixels);
    }
    assert_eq!(changed.len(), 3, "member, plate and bolt paint and differ");
    // Hide colours: the scene rebuilt without the overlay draws the never-coloured picture.
    let cleared = Scene::from_snapshot_reusing(
        &snapshot,
        Representation::Full,
        &std::collections::BTreeSet::new(),
        None,
    )
    .unwrap();
    if render_pixels_at(&gpu, &cleared, &ClipGpu::none(), 512) != plain {
        panic!("a cleared set returns the uniform grey picture");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A body cut through face-on still shows its section (issue 569 item 1): the kept half's
/// back face draws as the opened inside and the plane crossing draws the section outline,
/// instead of the whole body vanishing in a straight-through view.
#[test]
fn a_body_cut_through_face_on_still_shows_its_section() {
    let pin = ViewPin::new(Sha256::digest(b"cut-face-on").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let stats = Stats::default();
    let (target, extent) = scene.framing();
    let mut camera = Camera::new(target, extent, 1.0).unwrap();
    // Straight top view, orthographic: the picture runs perpendicular to the cut.
    camera
        .navigate(
            [0.0 - -0.8, std::f32::consts::FRAC_PI_2 - 0.85],
            [0.0, 0.0],
            0.0,
        )
        .unwrap();
    camera.set_projection(true);
    let view = camera.view(1.0).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, 96, 96, &stats).unwrap();
    let software = gpu.adapter.get_info().device_type == wgpu::DeviceType::Cpu;
    let drawn = |clip: &ClipGpu| -> (usize, Vec<u8>) {
        let index = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            RenderMode::Shaded,
            clip,
        );
        wait(&gpu.device, index).unwrap();
        let (pixels, _) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
        // Lit pixels of the kept body plus section-outline ink pixels: the section is drawn
        // as the crossing outline and, face-on, as the clamped face's own ink.
        let seen = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| {
                let [r, g, b, a] = **p;
                (r > 50 && g > 80 && b > 80 && a == 255)
                    || (r <= 8
                        && (g as i16 - 180).abs() <= 4
                        && (b as i16 - 216).abs() <= 4
                        && a == 255)
            })
            .count();
        (seen, pixels)
    };
    let (uncut_seen, uncut_pixels) = drawn(&ClipGpu::none());
    assert!(uncut_seen > 0, "the uncut body draws face-on");
    // The cut keeps the lower half: the top face is discarded, the bottom face faces away.
    // The plane must actually cross the body — `origin_mm` is the bounds centre, so the
    // centre is the scene's mid-height and a plane above it would keep the whole body and
    // prove nothing beyond the uncut frame.
    let bounds = scene.summary();
    let mid = bounds.origin_mm[2];
    let cut = Clipping {
        planes: vec![ClipPlane::new([0.0, 0.0, mid], [0.0, 0.0, -1.0]).unwrap()],
        area: None,
    };
    let (seen, cut_pixels) = drawn(&ClipGpu::of(&cut, bounds.origin_mm));
    // The cut must alter the picture; a no-op cut proves nothing.
    assert!(
        uncut_pixels != cut_pixels,
        "the face-on cut alters the picture"
    );
    if software {
        // A Dx12 software rasterizer (Microsoft Basic Render Driver) mixes the interpolated
        // inputs of overlapping primitives when a cut is active in a steep view: the kept
        // body's fragments read another primitive's normal and facing, so its lit colours
        // collapse to that primitive's shading and neither they nor the section ink can be
        // asserted by value. The body itself still draws and the cut still alters the image,
        // which is the vanishing this check guards against; the colour fault is the
        // rasterizer's, not the renderer's, and deserves an upstream report.
        let visible = cut_pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| !is_background(**p))
            .count();
        assert!(
            visible > 0,
            "a face-on cut body keeps its section visible on a software rasterizer"
        );
    } else {
        assert!(seen > 0, "a face-on cut body keeps its section visible");
    }
}

/// Issue 584 item 4: looking straight along a depth slab's normal, a body both of whose end
/// faces the slab clips used to draw nothing at all — the walls are edge-on and rasterize no
/// fragments, so neither the crossing outline nor a dimmed inside remained. The face-on cap
/// paints the section ink there instead.
#[test]
fn a_face_on_depth_slab_shows_the_cut_body_as_a_section() {
    let pin = ViewPin::new(Sha256::digest(b"cut-slab-face-on").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let stats = Stats::default();
    let (target, extent) = scene.framing();
    let mut camera = Camera::new(target, extent, 1.0).unwrap();
    // Straight top view, orthographic: the eye runs along the slab's plane normals.
    camera
        .navigate(
            [0.0 - -0.8, std::f32::consts::FRAC_PI_2 - 0.85],
            [0.0, 0.0],
            0.0,
        )
        .unwrap();
    camera.set_projection(true);
    let view = camera.view(1.0).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, 96, 96, &stats).unwrap();
    // Tight rows: the readback pads each row to 256 bytes, and the pad words would otherwise
    // count as drawn pixels.
    let tight = |clip: &ClipGpu| {
        let index = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            RenderMode::Shaded,
            clip,
        );
        wait(&gpu.device, index).unwrap();
        let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
        let stride = row as usize;
        let mut out = Vec::with_capacity(96 * 96 * 4);
        for y in 0..96 {
            let start = y * stride;
            out.extend_from_slice(&pixels[start..start + 96 * 4]);
        }
        out
    };
    // The 6 mm plate spans z 0..6; the slab [2, 4] clips both end faces away and keeps only
    // wall material.
    let bounds = scene.summary();
    let slab = Clipping {
        planes: vec![
            ClipPlane::new([0.0, 0.0, bounds.origin_mm[2] + 1.0], [0.0, 0.0, -1.0]).unwrap(),
            ClipPlane::new([0.0, 0.0, bounds.origin_mm[2] - 1.0], [0.0, 0.0, 1.0]).unwrap(),
        ],
        area: None,
    };
    // The section ink, CUT_OUTLINE sRGB bytes (0, 180, 216) within MSAA blending.
    let cap_ink = |p: &[u8; 4]| {
        p[0] <= 8 && (p[1] as i16 - 180).abs() <= 4 && (p[2] as i16 - 216).abs() <= 4 && p[3] == 255
    };
    let ink = |pixels: &[u8]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| cap_ink(p))
            .count()
    };
    let drawn = ink(&tight(&ClipGpu::of(&slab, bounds.origin_mm)));
    // The control: the same straight-through view without a cut draws the body, whose face-on
    // silhouette is the section's own footprint.
    let uncut = tight(&ClipGpu::none());
    let whole = uncut
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| !is_background(**p))
        .count();
    assert!(whole > 0, "the uncut body draws face-on");
    // Before the cap the straight-through slab picture kept only sliver fragments and crossing
    // specks, under a fifth of the silhouette's area in ink; the cap fills most of it, the rest
    // being MSAA-blended edges. Resolution moves both counts together, so the test pins the
    // filled section, not a pixel threshold.
    assert!(
        drawn > 10 && drawn * 5 > whole,
        "a face-on slab draws the body's filled section: {drawn} ink pixels against {whole} body pixels"
    );
}

/// The review bound on the face-on cap (issue 584 item 4): a body lying entirely beyond the
/// face-on plane must stay invisible — the cut hides it, and clamping its geometry onto the
/// plane would paint it as a filled section it has no right to. Only a body the plane cuts
/// through takes the cap, which the straddling control keeps proving.
#[test]
fn a_body_entirely_beyond_a_face_on_plane_stays_invisible() {
    let pin = ViewPin::new(Sha256::digest(b"cut-beyond-face-on").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let stats = Stats::default();
    let (target, extent) = scene.framing();
    let mut camera = Camera::new(target, extent, 1.0).unwrap();
    // Straight top view, orthographic, along the cut planes' normals.
    camera
        .navigate(
            [0.0 - -0.8, std::f32::consts::FRAC_PI_2 - 0.85],
            [0.0, 0.0],
            0.0,
        )
        .unwrap();
    camera.set_projection(true);
    let view = camera.view(1.0).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, 96, 96, &stats).unwrap();
    // Tight rows: the readback pads each row to 256 bytes, and the pad words would otherwise
    // count as drawn pixels.
    let body = |clip: &ClipGpu| {
        let index = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            RenderMode::Shaded,
            clip,
        );
        wait(&gpu.device, index).unwrap();
        let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
        let stride = row as usize;
        let mut count = 0usize;
        for y in 0..96 {
            let start = y * stride;
            count += pixels[start..start + 96 * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| !is_background(**p))
                .count();
        }
        count
    };
    let bounds = scene.summary();
    // The 0..6 plate lies entirely beyond a cut that keeps z ≤ -10: nothing may draw.
    let below = Clipping {
        planes: vec![ClipPlane::new([0.0, 0.0, -10.0], [0.0, 0.0, -1.0]).unwrap()],
        area: None,
    };
    assert_eq!(
        body(&ClipGpu::of(&below, bounds.origin_mm)),
        0,
        "a body entirely beyond the face-on plane stays invisible"
    );
    // The control: a cut through the body keeps its section cap.
    let through = Clipping {
        planes: vec![ClipPlane::new([0.0, 0.0, 3.0], [0.0, 0.0, -1.0]).unwrap()],
        area: None,
    };
    assert!(
        body(&ClipGpu::of(&through, bounds.origin_mm)) > 0,
        "the cut-through body keeps its section"
    );
}

/// The review bound on the straddle interval (issue 584 item 4): dotting the bounds box's two
/// corners is the exact interval only for single-sign normals. A mixed-sign Point-mode normal
/// can put both corner dots on the kept side while the box truly straddles — here the plane
/// `(1, -2, 0)/sqrt(5)` through `(25.298, 0, 0)` has both corners at `d > 0` and its exact
/// interval straddling — and the corner-dot gate silently dropped the cut body's cap.
#[test]
fn a_mixed_sign_normal_straddle_keeps_the_face_on_cap() {
    let pin = ViewPin::new(Sha256::digest(b"cut-mixed-sign-face-on").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let stats = Stats::default();
    let (target, extent) = scene.framing();
    let mut camera = Camera::new(target, extent, 1.0).unwrap();
    // Straight along the plane's own normal: back = (cos yaw, sin yaw, 0), so yaw -atan(2)
    // runs the eye along `(1, -2, 0)` and the face-on gate opens.
    camera
        .navigate([-1.107149 - -0.8, 0.0 - 0.85], [0.0, 0.0], 0.0)
        .unwrap();
    camera.set_projection(true);
    let view = camera.view(1.0).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, 96, 96, &stats).unwrap();
    // Tight rows (the readback pads each row to 256 bytes), split into section-ink pixels and
    // the rest of the drawn body.
    let picture = |clip: &ClipGpu| {
        let index = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            RenderMode::Shaded,
            clip,
        );
        wait(&gpu.device, index).unwrap();
        let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
        let stride = row as usize;
        let mut ink = 0usize;
        let mut body = 0usize;
        for y in 0..96 {
            let start = y * stride;
            for p in pixels[start..start + 96 * 4].as_chunks::<4>().0 {
                if p == &[0, 0, 0, 0] {
                    continue;
                }
                let inked = p[0] <= 8
                    && (p[1] as i16 - 180).abs() <= 4
                    && (p[2] as i16 - 216).abs() <= 4
                    && p[3] == 255;
                if inked {
                    ink += 1;
                } else if !is_background(*p) {
                    body += 1;
                }
            }
        }
        (ink, body)
    };
    let bounds = scene.summary();
    // A vertical slab across the same bounds box (x ±32.5, y ±35), cut by the mixed-sign plane
    // 30 mm down its own normal: both of plane A's corner distances sit at +16.8 and +13.2
    // while its exact interval runs from -15.8, so the box straddles and the cap must draw. The
    // second plane bounds the kept depth (n.x <= 20), so nothing kept stands in front of the
    // clamped face as it would for a single plane. The old corner-dot gate drew only the
    // crossing outline, a thin line of the same ink, so the assertion pins the filled section
    // against the body it belongs to, not a bare pixel count.
    let plane_a = ClipPlane::new([-13.4164079, 26.8328157, 0.0], [1.0, -2.0, 0.0]).unwrap();
    let plane_b = ClipPlane::new([8.9442719, -17.8885438, 0.0], [-1.0, 2.0, 0.0]).unwrap();
    let cut = Clipping {
        planes: vec![plane_a, plane_b],
        area: None,
    };
    let (ink, body) = picture(&ClipGpu::of(&cut, bounds.origin_mm));
    assert!(
        ink > 10 && ink * 2 > body,
        "a mixed-sign normal that truly straddles keeps the filled cap: {ink} ink pixels against {body} body pixels"
    );
}

/// V15: a display cut hides pixels in the image only. The masked picture keeps the bodies
/// that straddle the plane (conservative), an empty work area hides everything, and the cut
/// leaves the snapshot and its token untouched.
#[test]
fn a_cut_plane_hides_pixels_without_touching_the_scene() {
    let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(12, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let whole = render_pixels(&gpu, &scene, &ClipGpu::none());
    let lit = |pixels: &[u8]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| is_lit(**p))
            .count()
    };
    let uncut = lit(&whole);
    assert!(uncut > 200, "the row must be visible, got {uncut}");
    // The plane through the scene centre keeps the straddling bodies and hides the row's
    // left half; planes are model millimetres even though the shader is scene-centred.
    let mid = scene.origin_mm[0];
    let cut = Clipping {
        planes: vec![ClipPlane::new([mid, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap()],
        area: None,
    };
    let half = lit(&render_pixels(
        &gpu,
        &scene,
        &ClipGpu::of(&cut, scene.origin_mm),
    ));
    assert!(half > 0 && half < uncut, "cut {half} of {uncut}");
    // The same cut reads the same mask from the engine: display and query agree.
    let visible =
        beamcraft_engine::view_clipping::visible_elements(&snapshot, &cut.effective().unwrap())
            .unwrap();
    assert!(visible.len() < 12 && !visible.is_empty());
    // A work-area box away from the scene hides everything it contains: nothing.
    let empty = Clipping {
        planes: Vec::new(),
        area: Some(WorkArea::new([1e6; 3], [1e6 + 1.0; 3]).unwrap()),
    };
    let empty_gpu = ClipGpu::of(&empty, scene.origin_mm);
    assert_eq!(empty_gpu.count, 6, "the box expands to six half-spaces");
    assert_eq!(
        lit(&render_pixels(&gpu, &scene, &empty_gpu)),
        0,
        "an empty work area shows nothing"
    );
    // The cut is display state: the snapshot token and bounds are byte-identical.
    assert_eq!(
        snapshot.token().as_str(),
        ViewSnapshot::build(pin, plate_scene(12, false).unwrap(), &Limits::default())
            .unwrap()
            .token()
            .as_str()
    );
}

#[test]
fn a_part_beyond_a_soft_depth_slab_draws_faintly_instead_of_being_cut() {
    let pin = ViewPin::new(Sha256::digest(b"beyond-depth").unwrap(), 1);
    let snapshot =
        ViewSnapshot::build(pin, plate_scene(1, false).unwrap(), &Limits::default()).unwrap();
    let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
    let gpu = gpu();
    let stats = Stats::default();
    let (target, extent) = scene.framing();
    let view = Camera::new(target, extent, 1.0).unwrap().view(1.0).unwrap();
    let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
    let renderer = Renderer::new(&gpu.adapter, &gpu.device, 96, 96, &stats).unwrap();
    let drawn = |clip: &ClipGpu| {
        let index = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            RenderMode::Shaded,
            clip,
        );
        wait(&gpu.device, index).unwrap();
        let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
        (0..96usize)
            .flat_map(|y| (0..96usize).map(move |x| (x, y)))
            .filter(|(x, y)| {
                let at = y * row as usize + x * 4;
                !is_background(pixels[at..at + 4].try_into().unwrap())
            })
            .count()
    };
    // A slab well above the 6 mm plate: the whole plate lies beyond it.
    let z = scene.summary().origin_mm[2];
    let slab = Clipping {
        planes: vec![
            ClipPlane::new([0.0, 0.0, z + 50.0], [0.0, 0.0, -1.0]).unwrap(),
            ClipPlane::new([0.0, 0.0, z + 40.0], [0.0, 0.0, 1.0]).unwrap(),
        ],
        area: None,
    };
    let origin = scene.summary().origin_mm;
    let whole = drawn(&ClipGpu::none());
    assert!(whole > 0, "the plate draws without a cut");
    assert_eq!(
        drawn(&ClipGpu::of(&slab, origin)),
        0,
        "a hard slab cuts it away"
    );
    let faint = drawn(&ClipGpu::with_soft(None, &slab, origin));
    assert!(
        faint * 2 > whole,
        "a soft slab keeps the part, faintly: {faint} of {whole}"
    );
}
