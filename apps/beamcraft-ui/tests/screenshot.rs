// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, MPL-2.0.

//! `screenshot-view` end to end: the CLI command finds the `beamcraft-ui` binary next to
//! itself, renders the store's published head through the native viewport renderer offscreen,
//! and writes a PNG. Requires a native/software adapter and both binaries next to each other;
//! missing prerequisites fail acceptance, they never skip.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support;
use image::GenericImageView;
use std::path::Path;
use std::process::Command;

/// The background bands of the renderer's clear colour, as the pixel tests use them: the dark
/// clear colour quantized, with the same one-step tolerance the other pixel tests use (issue
/// 562 item 36 moved it from rgb(5, 8, 13) to rgb(23, 33, 43)).
fn is_background([r, g, b, a]: [u8; 4]) -> bool {
    let [dr, dg, db] = [
        beamcraft_ui::render::DARK_BACKGROUND.r,
        beamcraft_ui::render::DARK_BACKGROUND.g,
        beamcraft_ui::render::DARK_BACKGROUND.b,
    ]
    .map(|c| (c * 255.0).round() as u8);
    let near = |channel: u8, expected: u8| {
        i16::from(channel) - i16::from(expected) <= 1
            && i16::from(expected) - i16::from(channel) <= 1
    };
    near(r, dr) && near(g, dg) && near(b, db) && a == 255
}

/// Runs the CLI next to this package's binary; fails the test on a nonzero exit.
fn run_expect_success(cli: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new(cli).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    output.stdout
}

/// Runs the CLI expecting the typed rejection with `code`, and returns its exit status.
fn run_expect_rejection(cli: &Path, args: &[&str], code: &str) -> i32 {
    let output = Command::new(cli).args(args).output().unwrap();
    let body = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(output.status.code(), Some(2), "{args:?}: {body:?}");
    assert_eq!(
        beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT)
            .unwrap()
            .get("code")
            .unwrap()
            .string()
            .unwrap(),
        code,
        "{args:?}: {body:?}"
    );
    output.status.code().unwrap()
}

/// A colour-sets file body holding the sets given: each one rule, `type eq plate`, in the
/// set's colour, the same shape `colour_sets::Sets::decode` reads.
fn sets_file(sets: &[(&str, [u8; 3])]) -> Vec<u8> {
    use beamcraft_json::Json;
    let plate_rule = Json::object([
        ("field", Json::text("type")),
        ("op", Json::text("eq")),
        ("value", Json::text("plate")),
    ]);
    Json::object([
        ("version", Json::uint(1)),
        (
            "sets",
            Json::Array(
                sets.iter()
                    .map(|(name, colour)| {
                        Json::object([
                            ("name", Json::text(*name)),
                            (
                                "rules",
                                Json::Array(vec![Json::object([
                                    ("rule", plate_rule.clone()),
                                    (
                                        "colour",
                                        Json::Array(
                                            colour
                                                .iter()
                                                .map(|c| Json::uint(u64::from(*c)))
                                                .collect(),
                                        ),
                                    ),
                                    ("transparency", Json::Number("0.0".into())),
                                ])]),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
    .encode(&beamcraft_json::Limits::DEFAULT)
    .unwrap()
}

#[test]
fn standalone_viewport_opens_a_model_without_the_cli() {
    use beamcraft_commands::part_creation::{NewPart, Outline, Shape};
    use beamcraft_commands::worker::create_part_at;
    use beamcraft_host::control::{Cancellation, Control};

    let ui = Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"));
    let worker = support::worker_for(ui);
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("standalone-{}", support::boot_nonce()));
    let bin = root.join("bin");
    let store = root.join("store");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&store).unwrap();
    let installed_ui = bin.join(ui.file_name().unwrap());
    let installed_worker = bin.join(worker.file_name().unwrap());
    std::fs::copy(ui, &installed_ui).unwrap();
    std::fs::copy(worker, &installed_worker).unwrap();
    assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 2);

    let control = Control::new(None, Cancellation::default()).unwrap();
    create_part_at(
        &installed_worker,
        NewPart {
            store: store.clone(),
            actor: None,
            name: Some("Standalone plate".to_owned()),
            class: 0,
            material: None,
            plane: None,
            shape: Shape::Plate {
                outline: Outline::Rectangle {
                    width_mm: 300.0,
                    length_mm: 600.0,
                },
                thickness_mm: 20.0,
                thickness_side: None,
            },
        },
        &control,
    )
    .unwrap();
    let image = root.join("standalone.png");
    let output = Command::new(installed_ui)
        .env("PATH", &bin)
        .arg("--store")
        .arg(store)
        .arg("--screenshot")
        .arg(&image)
        .args(["--width", "320", "--height", "240"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let image = image::open(image).unwrap().to_rgba8();
    assert_eq!(image.dimensions(), (320, 240));
    assert!(image.pixels().any(|pixel| !is_background(pixel.0)));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn screenshot_view_renders_a_received_ifc_with_a_see_through_hole() {
    // The display issue: BeamCraft could write an IFC but nothing could render it back.
    // `screenshot-view --source` reads the committed export path end to end: the CLI reads
    // the store, writes the IFC, reads its placed bodies and renders them through the same
    // viewport renderer, and no store is opened by the source branch.
    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("ifc-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    std::fs::create_dir_all(&store).unwrap();
    let store = store.to_str().unwrap();
    run_expect_success(
        &cli,
        &[
            "create-plate",
            "--store",
            store,
            "--width",
            "120",
            "--length",
            "80",
            "--thickness",
            "10",
            "--name",
            "PL-A",
            "--new-id",
            "019a7bf0-0000-7000-8000-00000000a001",
            "--op-id",
            "019a7bf0-0000-7000-8000-00000000c001",
        ],
    );
    run_expect_success(
        &cli,
        &[
            "add-hole",
            "--store",
            store,
            "--id",
            "019a7bf0-0000-7000-8000-00000000a001",
            "--hole-round",
            "60,40,18",
            "--operation-id",
            "019a7bf0-0000-7000-8000-00000000c002",
        ],
    );
    let source = root.join("repro.ifc");
    run_expect_success(
        &cli,
        &[
            "export-ifc",
            "--store",
            store,
            "--out",
            source.to_str().unwrap(),
        ],
    );
    let out = root.join("ifc.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--source",
            source.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--yaw",
            "0",
            "--pitch",
            "1.52",
            "--projection",
            "ortho",
            "--background",
            "light",
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(
        reply.get("outcome").unwrap().string().unwrap(),
        "screenshot_saved"
    );
    assert_eq!(reply.get("elements").unwrap().unsigned().unwrap(), 1);
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    let rgba = image::open(&out).unwrap().to_rgba8();
    assert_eq!((rgba.width(), rgba.height()), (1280, 800));
    // The plate fills the fitted frame; its centre is the 18 mm hole at (60, 40), and the
    // paper shows through it: every pixel within 30 px of the centre is background, while
    // the plate body left and right of the hole is drawn.
    let paper = |p: [u8; 4]| p[0] >= 240 && p[1] >= 240 && p[2] >= 240;
    let (cx, cy) = (640i64, 400i64);
    for dy in -30i64..=30 {
        for dx in -30i64..=30 {
            if dx * dx + dy * dy <= 900 {
                let pixel = rgba.get_pixel((cx + dx) as u32, (cy + dy) as u32).0;
                assert!(
                    paper(pixel),
                    "the hole is not see-through at ({dx},{dy}): {pixel:?}"
                );
            }
        }
    }
    let plate_left = rgba.get_pixel((cx - 150) as u32, cy as u32).0;
    let plate_right = rgba.get_pixel((cx + 150) as u32, cy as u32).0;
    assert!(!paper(plate_left), "{plate_left:?}");
    assert!(!paper(plate_right), "{plate_right:?}");
    // The refusals: a source that is not a STEP file, both a store and a source, and the
    // store-only extras.
    let garbage = root.join("garbage.ifc");
    std::fs::write(&garbage, "not a step file\n").unwrap();
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--source",
            garbage.to_str().unwrap(),
            "--out",
            root.join("no.png").to_str().unwrap(),
        ],
        "INVALID_ARGUMENT",
    );
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--source",
            source.to_str().unwrap(),
            "--out",
            root.join("no.png").to_str().unwrap(),
        ],
        "INVALID_ARGUMENT",
    );
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--source",
            source.to_str().unwrap(),
            "--out",
            root.join("no.png").to_str().unwrap(),
            "--grids",
            "true",
        ],
        "INVALID_ARGUMENT",
    );
    assert!(!root.join("no.png").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn task_screenshot_saves_the_checked_snapshot_and_refuses_a_moved_head() {
    use beamcraft_json::{Json, Limits, decode};
    use beamcraft_model::digest::Sha256;

    let ui = Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"));
    let cli = support::cli(ui).expect("the beamcraft CLI is required next to the UI binary");
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("task-{}", support::boot_nonce()));
    let store = root.join("store");
    std::fs::create_dir_all(&store).unwrap();
    let store = store.to_str().unwrap();
    let run = |args: &[&str]| decode(&run_expect_success(&cli, args), &Limits::DEFAULT).unwrap();
    let material = run(&["define-material", "--store", store, "--density", "7850"]);
    let material = material
        .get("definition")
        .unwrap()
        .get("digest")
        .unwrap()
        .string()
        .unwrap();
    let revision = || run(&["open-revision", "--store", store]);
    let project = revision();
    let project_id = project.get("project_id").unwrap().string().unwrap();
    let plate = "019a7bf0-0000-7000-8000-00000000a001";
    let specification = Json::object([
        ("version", Json::uint(1)),
        ("project_id", Json::text(project_id)),
        (
            "requirements",
            Json::Array(vec![Json::object([
                ("type", Json::text("element")),
                ("id", Json::text(plate)),
                ("kind", Json::text("plate")),
            ])]),
        ),
    ])
    .encode(&Limits::DEFAULT)
    .unwrap();
    let approved = root.join("approved-task.json");
    std::fs::write(&approved, &specification).unwrap();
    let digest = Sha256::digest(&specification).unwrap().to_string();
    let script = root.join("script.json");
    let line = [
        "create-plate",
        "--store",
        store,
        "--new-id",
        plate,
        "--width",
        "120",
        "--length",
        "80",
        "--thickness",
        "10",
        "--material-digest",
        material,
    ];
    let commands = Json::Array(vec![Json::Array(
        line.into_iter().map(Json::text).collect(),
    )]);
    std::fs::write(&script, commands.encode(&Limits::DEFAULT).unwrap()).unwrap();

    let image = root.join("final.png");
    let result = Command::new(&cli)
        .args(["run-script", "--store", store, "--file"])
        .arg(script)
        .arg("--task-screenshot")
        .arg(&image)
        .env("BEAMCRAFT_TASK_SPEC", approved)
        .env("BEAMCRAFT_TASK_SPEC_SHA256", &digest)
        .output()
        .unwrap();
    let reply = decode(&result.stdout, &Limits::DEFAULT).unwrap();
    assert!(result.status.success(), "{reply:?}");
    let checks = reply.get("checks").unwrap();
    let task = checks.get("task").unwrap();
    assert_eq!(task.get("status").unwrap().string(), Ok("green"));
    assert_eq!(task.get("sha256").unwrap().string(), Ok(digest.as_str()));
    let head = revision();
    assert_eq!(checks.get("revision_id"), head.get("revision_id"));
    assert_eq!(checks.get("manifest_digest"), head.get("manifest_digest"));
    let shot = reply.get("task_screenshot").unwrap();
    assert_eq!(
        shot.get("outcome").unwrap().string(),
        Ok("screenshot_saved")
    );
    assert!(shot.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    let bytes = std::fs::read(image).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(
        image::load_from_memory(&bytes).unwrap().dimensions(),
        (1280, 800)
    );

    run(&[
        "update-element",
        "--store",
        store,
        "--id",
        plate,
        "--name",
        "Later revision",
    ]);
    let stale = root.join("stale.png");
    let checked_manifest = checks.get("manifest_digest").unwrap().string().unwrap();
    run_expect_rejection(
        ui,
        &[
            "--store",
            store,
            "--screenshot",
            stale.to_str().unwrap(),
            "--expected-manifest-digest",
            checked_manifest,
        ],
        "BASE_REVISION_MISMATCH",
    );
    assert!(!stale.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn screenshot_view_renders_the_head_through_the_ui_binary() {
    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("store-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.to_str().unwrap();
    run_expect_success(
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
        ],
    );
    // A member on the plate, so the render shows both catalogue hues (issue 535).
    run_expect_success(
        &cli,
        &[
            "define-profile",
            "--store",
            store,
            "--width",
            "200",
            "--height",
            "80",
            "--name",
            "RECT 200x80",
        ],
    );
    run_expect_success(
        &cli,
        &[
            "create-member",
            "--store",
            store,
            "--profile",
            "RECT 200x80",
            "--start",
            "100,250,10",
            "--end",
            "300,250,10",
        ],
    );
    let out = root.join("shot.png");
    let out_str = out.to_str().unwrap();
    let stdout = run_expect_success(
        &cli,
        &["screenshot-view", "--store", store, "--out", out_str],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(
        reply.get("outcome").unwrap().string().unwrap(),
        "screenshot_saved"
    );
    assert_eq!(reply.get("width").unwrap().unsigned().unwrap(), 1280);
    assert_eq!(reply.get("height").unwrap().unsigned().unwrap(), 800);
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    // The file is a real PNG of the reported size with a visible share of lit pixels, and the
    // default catalogue colours ride the screenshot (issue 535): the plate reads yellow and the
    // member reads blue-grey, as the window's freshly opened model does. The tint multiplies the
    // shaded base colour, so the test separates the hues by channel dominance (measured bands:
    // plate 160,146,55 and 64,73,30; member 85,110,132 and 34,55,73; background 5,8,13).
    let bytes = std::fs::read(&out).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG signature");
    let image = image::load_from_memory(&bytes).unwrap();
    assert_eq!((image.width(), image.height()), (1280, 800));
    let rgba = image.to_rgba8();
    let lit = rgba.pixels().filter(|p| !is_background(p.0)).count();
    assert!(lit > 200, "lit pixels {lit}");
    let yellow = rgba
        .pixels()
        .filter(|p| p.0[0] > 50 && p.0[0] > p.0[2] + 30)
        .count();
    assert!(yellow > 10_000, "yellow plate pixels {yellow}");
    let member = rgba
        .pixels()
        .filter(|p| p.0[2] > 50 && p.0[2] > p.0[0] + 30)
        .count();
    assert!(member > 2_000, "member pixels {member}");
    // An explicit size is honoured.
    let small = root.join("small.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            small.to_str().unwrap(),
            "--width",
            "320",
            "--height",
            "240",
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(reply.get("width").unwrap().unsigned().unwrap(), 320);
    assert_eq!(reply.get("height").unwrap().unsigned().unwrap(), 240);
    assert_eq!(
        image::load_from_memory(&std::fs::read(&small).unwrap())
            .unwrap()
            .dimensions(),
        (320, 240)
    );
    // An explicit orbit direction is honoured and still frames the whole scene.
    let side = root.join("side.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            side.to_str().unwrap(),
            "--yaw",
            "-0.35",
            "--pitch",
            "0.25",
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    // The orthographic projection with zoom and pan renders a close-up of the same scene.
    let ortho = root.join("ortho.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            ortho.to_str().unwrap(),
            "--projection",
            "ortho",
            "--zoom",
            "1.27",
            "--pan",
            "7,-241",
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    // Every documented option in one invocation: ten options make twenty argv entries, the
    // exact bound the CLI's KEY VALUE-pairs admission has to cover for a fully specified
    // call, with neutral zoom and pan so the fitted ortho frame still holds the scene.
    let full = root.join("full.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            full.to_str().unwrap(),
            "--width",
            "640",
            "--height",
            "480",
            "--samples",
            "1",
            "--yaw",
            "-0.35",
            "--pitch",
            "0.25",
            "--projection",
            "ortho",
            "--zoom",
            "0",
            "--pan",
            "0,0",
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(reply.get("width").unwrap().unsigned().unwrap(), 640);
    assert_eq!(reply.get("height").unwrap().unsigned().unwrap(), 480);
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    // An unknown projection value is refused by the ui and relayed as an input refusal.
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            root.join("badproj.png").to_str().unwrap(),
            "--projection",
            "isometric",
        ],
        "INVALID_ARGUMENT",
    );
    // An out-of-range pitch is refused by the ui and relayed as an input refusal.
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            root.join("bad.png").to_str().unwrap(),
            "--pitch",
            "2.0",
        ],
        "INVALID_ARGUMENT",
    );
    // An existing output file is refused before the render runs.
    run_expect_rejection(
        &cli,
        &["screenshot-view", "--store", store, "--out", out_str],
        "INVALID_ARGUMENT",
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn screenshot_view_takes_a_colour_set_and_a_light_background() {
    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("appearance-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.to_str().unwrap();
    // The same store shape as the catalogue test: a plate and a member on it.
    run_expect_success(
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
        ],
    );
    run_expect_success(
        &cli,
        &[
            "define-profile",
            "--store",
            store,
            "--width",
            "200",
            "--height",
            "80",
            "--name",
            "RECT 200x80",
        ],
    );
    run_expect_success(
        &cli,
        &[
            "create-member",
            "--store",
            store,
            "--profile",
            "RECT 200x80",
            "--start",
            "100,250,10",
            "--end",
            "300,250,10",
        ],
    );
    let one = root.join("one-set.json");
    std::fs::write(&one, sets_file(&[("Ink plates", [200, 60, 40])])).unwrap();
    let two = root.join("two-sets.json");
    std::fs::write(
        &two,
        sets_file(&[("First", [200, 60, 40]), ("Second", [10, 20, 30])]),
    )
    .unwrap();

    // A file set plus the light background (issue 537): the plate reads the set's red, the
    // catalogue tints are gone, and the clear colour is the paper value rgb(245,246,248)
    // within the quantization band the pixel tests use.
    let styled = root.join("styled.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            styled.to_str().unwrap(),
            "--colour-set",
            one.to_str().unwrap(),
            "--background",
            "light",
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(
        reply.get("outcome").unwrap().string().unwrap(),
        "screenshot_saved"
    );
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    let image = image::load_from_memory(&std::fs::read(&styled).unwrap()).unwrap();
    let rgba = image.to_rgba8();
    let paper = rgba
        .pixels()
        .filter(|p| {
            (244..=246).contains(&p.0[0])
                && (245..=247).contains(&p.0[1])
                && (247..=249).contains(&p.0[2])
                && p.0[3] == 255
        })
        .count();
    assert!(paper > 1280 * 800 / 2, "paper background pixels {paper}");
    // The set's red tint reaches the plate: channel dominance over the whole plate area,
    // separated like the catalogue test's yellow (shaded faces included).
    let ink = rgba
        .pixels()
        .filter(|p| {
            u16::from(p.0[0]) > 60
                && u16::from(p.0[0]) > u16::from(p.0[1]) + 40
                && u16::from(p.0[0]) > u16::from(p.0[2]) + 40
        })
        .count();
    assert!(ink > 10_000, "set-coloured plate pixels {ink}");
    // Neither catalogue hue survives: the file set replaced the default overlay.
    let yellow = rgba
        .pixels()
        .filter(|p| u16::from(p.0[1]) > 100 && u16::from(p.0[1]) > u16::from(p.0[2]) + 50)
        .count();
    assert!(yellow < 100, "catalogue yellow pixels left {yellow}");
    // A built-in preset name picks the preset and renders normally.
    let preset = root.join("preset.png");
    run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            preset.to_str().unwrap(),
            "--colour-set",
            "Part classes",
        ],
    );
    // Refusals: an unreadable path, a file with two sets of its own, a bad background value.
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            root.join("missing.png").to_str().unwrap(),
            "--colour-set",
            root.join("missing.json").to_str().unwrap(),
        ],
        "INVALID_ARGUMENT",
    );
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            root.join("twosets.png").to_str().unwrap(),
            "--colour-set",
            two.to_str().unwrap(),
        ],
        "INVALID_ARGUMENT",
    );
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            root.join("medium.png").to_str().unwrap(),
            "--background",
            "medium",
        ],
        "INVALID_ARGUMENT",
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Issue 545: a plate kept degenerate (a self-crossing contour, saved under D-7) no longer
/// makes the whole revision unviewable; the screenshot leaves it out and draws the rest.
#[test]
fn screenshot_view_draws_the_rest_of_a_revision_with_a_degenerate_plate() {
    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("degenerate-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.to_str().unwrap();
    run_expect_success(
        &cli,
        &[
            "create-plate",
            "--store",
            store,
            "--contour",
            "0,0;200,200;200,0;0,200",
            "--thickness",
            "12",
            "--name",
            "BOWTIE",
        ],
    );
    run_expect_success(
        &cli,
        &[
            "define-profile",
            "--store",
            store,
            "--width",
            "200",
            "--height",
            "80",
            "--name",
            "RECT 200x80",
        ],
    );
    run_expect_success(
        &cli,
        &[
            "create-member",
            "--store",
            store,
            "--profile",
            "RECT 200x80",
            "--start",
            "0,0,0",
            "--end",
            "2000,0,0",
        ],
    );
    let out = root.join("degenerate.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            out.to_str().unwrap(),
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(
        reply.get("outcome").unwrap().string().unwrap(),
        "screenshot_saved"
    );
    assert_eq!(reply.get("elements").unwrap().unsigned().unwrap(), 1);
    let rgba = image::open(&out).unwrap().to_rgba8();
    let member = rgba
        .pixels()
        .filter(|p| p.0[2] > 50 && p.0[2] > p.0[0] + 30)
        .count();
    assert!(member > 2_000, "member pixels {member}");
}

/// The horizontal and vertical extent, in pixels, of everything that is not the light paper.
fn ink_extent(path: &Path) -> (u32, u32) {
    let rgba = image::open(path).unwrap().to_rgba8();
    let paper = |p: &image::Rgba<u8>| p.0[0] >= 240 && p.0[1] >= 240 && p.0[2] >= 240;
    let (mut x0, mut x1, mut y0, mut y1) = (u32::MAX, 0, u32::MAX, 0);
    for (x, y, p) in rgba.enumerate_pixels() {
        if !paper(p) {
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
    }
    (x1.saturating_sub(x0), y1.saturating_sub(y0))
}

/// Issue 543: the headless screenshot draws the project grids the window draws, with their
/// labels, and fits the camera over model and grids together; `--grids false` keeps the
/// model-only picture.
#[test]
fn screenshot_view_draws_and_fits_the_project_grids() {
    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("grids-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.to_str().unwrap();
    run_expect_success(
        &cli,
        &[
            "create-grid",
            "--store",
            store,
            "--name",
            "G1",
            "--u-expression",
            "0 3*4000",
            "--v-expression",
            "0 2*6000",
        ],
    );
    run_expect_success(
        &cli,
        &[
            "define-profile",
            "--store",
            store,
            "--width",
            "200",
            "--height",
            "300",
            "--name",
            "R200x300",
        ],
    );
    run_expect_success(
        &cli,
        &[
            "create-member",
            "--store",
            store,
            "--profile",
            "R200x300",
            "--start",
            "0,0,0",
            "--end",
            "8000,0,0",
        ],
    );
    let shot = |name: &str, grids: &str| {
        let out = root.join(name);
        let stdout = run_expect_success(
            &cli,
            &[
                "screenshot-view",
                "--store",
                store,
                "--out",
                out.to_str().unwrap(),
                "--yaw",
                "0",
                "--pitch",
                "1.52",
                "--projection",
                "ortho",
                "--background",
                "light",
                "--grids",
                grids,
            ],
        );
        let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
        (out, reply.get("grid_lines").unwrap().unsigned().unwrap())
    };
    let (with, lines) = shot("grids.png", "true");
    assert_eq!(lines, 7);
    let (without, none) = shot("no-grids.png", "false");
    assert_eq!(none, 0);
    let (gw, gh) = ink_extent(&with);
    let (mw, mh) = ink_extent(&without);
    // With grids the frame holds the whole 16 m x 16 m guide square: ink spans a near-square
    // region on both axes, where the model-only frame is one bar.
    assert!(gw > 300 && gh > 300, "grid ink extent {gw}x{gh}");
    assert!(mw.min(mh) < 100, "model-only ink extent {mw}x{mh}");
    // An unknown value is refused before any render.
    let bad = root.join("bad.png");
    run_expect_rejection(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            bad.to_str().unwrap(),
            "--grids",
            "maybe",
        ],
        "INVALID_ARGUMENT",
    );
    assert!(!bad.exists());
}

#[test]
fn screenshot_view_relays_the_cli_refusal_of_another_layer_mapping() {
    // Issue 555 finding 6: a store pinned to another layer mapping is refused by the CLI's
    // export with UNSUPPORTED_VERSION; the window relays it and `screenshot-view` re-issues
    // the same code and the original message instead of INVALID_ARGUMENT.
    use beamcraft_host::revision::{
        ExpectedBase, LayerEntry, NoFault, RevisionDraft, RevisionStore, Uuid7,
    };
    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("schema-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.to_str().unwrap();
    run_expect_success(
        &cli,
        &[
            "create-plate",
            "--store",
            store,
            "--width",
            "100",
            "--length",
            "100",
            "--thickness",
            "10",
        ],
    );
    // Re-commit the head with every schema pin replaced, as a store of another build arrives.
    let opened = run_expect_success(&cli, &["open-revision", "--store", store]);
    let opened = beamcraft_json::decode(&opened, &beamcraft_json::Limits::DEFAULT).unwrap();
    let build = opened
        .get("schema")
        .unwrap()
        .get("build_digest")
        .unwrap()
        .string()
        .unwrap()
        .to_owned();
    let other = "b".repeat(64);
    let revisions = RevisionStore::new(beamcraft_host::storage::BlobStore::new(&root).unwrap());
    let head = revisions.open().unwrap();
    let content = head.manifest().content();
    let mut ids = beamcraft_host::ids::IdSource::system();
    let mut entries = Vec::new();
    for entry in content.entries() {
        let text = String::from_utf8(head.layer_bytes(entry.name()).unwrap())
            .unwrap()
            .replace(&build, &other);
        revisions.blobs().publish(text.as_bytes()).unwrap();
        entries.push(LayerEntry::from_bytes(entry.name(), entry.role(), text.as_bytes()).unwrap());
    }
    let draft = RevisionDraft {
        project: content.project().clone(),
        workspace: content.workspace().clone(),
        revision: Uuid7::parse(&ids.next_id().unwrap().to_string()).unwrap(),
        op: Uuid7::parse(&ids.next_id().unwrap().to_string()).unwrap(),
        workspace_generation: content.workspace_generation() + 1,
        schema: content.schema(),
        root_layer: content.root_layer().to_owned(),
        entries,
    };
    revisions
        .commit_with(
            &draft,
            &ExpectedBase::Revision(head.info().revision().clone()),
            None,
            &mut NoFault,
        )
        .unwrap();
    let out = root.join("refused.png");
    let output = Command::new(&cli)
        .args([
            "screenshot-view",
            "--store",
            store,
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let body = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(output.status.code(), Some(2), "{body}");
    let reply = beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(
        reply.get("code").unwrap().string().unwrap(),
        "UNSUPPORTED_VERSION",
        "{body}"
    );
    assert!(
        reply
            .get("message")
            .unwrap()
            .string()
            .unwrap()
            .contains("layer schema digest mismatch"),
        "{body}"
    );
    assert!(!out.exists());
}

#[test]
fn screenshot_view_flags_an_empty_frame_and_names_the_zoom_range() {
    // Issue 607: a frame in which every pixel is the background is flagged in the summary
    // (the PNG is still written, the outcome stays `screenshot_saved`), and the refusal of an
    // out-of-range zoom names the accepted range instead of printing the usage line.
    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("empty-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.to_str().unwrap();
    run_expect_success(
        &cli,
        &[
            "create-plate",
            "--store",
            store,
            "--width",
            "120",
            "--length",
            "80",
            "--thickness",
            "10",
        ],
    );
    // The model panned far off the frame: the empty render is flagged, still saved, exit 0.
    let empty = root.join("empty.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            empty.to_str().unwrap(),
            "--pan",
            "10000,0",
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(
        reply.get("outcome").unwrap().string().unwrap(),
        "screenshot_saved"
    );
    assert_eq!(reply.get("lit_pixels").unwrap().unsigned().unwrap(), 0);
    assert!(
        reply
            .get("warning")
            .unwrap()
            .string()
            .unwrap()
            .contains("none of the model"),
        "{stdout:?}"
    );
    assert!(
        std::fs::read(&empty)
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );
    // A frame that holds the model carries no warning.
    let filled = root.join("filled.png");
    let stdout = run_expect_success(
        &cli,
        &[
            "screenshot-view",
            "--store",
            store,
            "--out",
            filled.to_str().unwrap(),
        ],
    );
    let reply = beamcraft_json::decode(&stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    assert!(reply.get("warning").is_err(), "{stdout:?}");
    // The refusal of an out-of-range zoom names the range, not the whole usage line.
    let refused = root.join("refused.png");
    let output = Command::new(&cli)
        .args([
            "screenshot-view",
            "--store",
            store,
            "--out",
            refused.to_str().unwrap(),
            "--zoom",
            "11",
        ])
        .output()
        .unwrap();
    let body = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(output.status.code(), Some(2), "{body}");
    let reply = beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(
        reply.get("code").unwrap().string().unwrap(),
        "INVALID_ARGUMENT",
        "{body}"
    );
    let message = reply.get("message").unwrap().string().unwrap();
    assert!(message.contains("-10 to 10"), "{message}");
    assert!(!message.contains("usage:"), "{message}");
    assert!(!refused.exists());
}

#[test]
fn native_offscreen_views_run_without_a_cli_binary() {
    let ui = Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"));
    let worker_name = format!("beamcraft-usd-worker{}", std::env::consts::EXE_SUFFIX);
    let worker = ui.parent().unwrap().join(&worker_name);
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("standalone-ifc-{}", support::boot_nonce()));
    std::fs::create_dir_all(&root).unwrap();
    let installed = root.join(ui.file_name().unwrap());
    let installed_worker = root.join(&worker_name);
    std::fs::copy(ui, &installed).unwrap();
    std::fs::copy(worker, &installed_worker).unwrap();
    let source = root.join("plate-hole.ifc");
    std::fs::copy(workspace.join("tests/fixtures/ifc/plate-hole.ifc"), &source).unwrap();
    let screenshot = root.join("view.png");
    assert!(
        !root
            .join(format!("beamcraft{}", std::env::consts::EXE_SUFFIX))
            .exists()
    );
    let output = Command::new(&installed)
        .current_dir(&root)
        .env("PATH", &root)
        .arg("--source")
        .arg(source)
        .arg("--screenshot")
        .arg(&screenshot)
        .args(["--width", "320", "--height", "240"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(image::open(screenshot).unwrap().dimensions(), (320, 240));
    use beamcraft_commands::plate::{CreateRequest, create_plate};
    use beamcraft_host::revision::{NoFault, RevisionStore, Uuid7};
    use beamcraft_host::storage::BlobStore;
    use beamcraft_model::command::Placement;
    use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
    use steel::engine::command::origin_rectangle_contour;
    use steel::model::command::CreatePlate;

    let store_path = root.join("store");
    std::fs::create_dir(&store_path).unwrap();
    steel::layer::install();
    let store = RevisionStore::new(BlobStore::new(&store_path).unwrap());
    let id = "019a7bf0-0000-7000-8000-00000000a001";
    create_plate(
        &store,
        &CreateRequest {
            op_id: OpId::parse(id).unwrap(),
            revision_id: RevisionId::parse(id).unwrap(),
            actor: Uuid7::parse(id).unwrap(),
            project: ProjectId::parse(id).unwrap(),
            workspace: WorkspaceId::parse(id).unwrap(),
            command: CreatePlate {
                new_id: ElementId::parse(id).unwrap(),
                name: "Plate".to_owned(),
                class: 0,
                contour_points_mm: origin_rectangle_contour(120.0, 80.0).unwrap(),
                thickness_mm: 10.0,
                thickness_side: None,
                corners: Vec::new(),
                placement: Placement::IDENTITY,
                material_digest: None,
                holes_mm: Vec::new(),
            },
        },
        &mut NoFault,
    )
    .unwrap();
    let output = Command::new(&installed)
        .current_dir(&root)
        .env("PATH", &root)
        .arg("--store")
        .arg(&store_path)
        .args(["--metrics", "1", "--width", "320", "--height", "240"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    // A scripted reply never carries the window-closed exit line (issue 849).
    assert!(!stdout.contains("window_closed"), "{stdout}");
    let metrics = beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    assert_eq!(metrics.get("elements").unwrap().float().unwrap(), 1.0);

    use beamcraft_commands::annotation::{CreatePlacement, Placement as AnnotationPlacement};
    use beamcraft_commands::worker::{self, DeleteElement};
    use beamcraft_host::control::{Cancellation, Control};
    let control = Control::new(None, Cancellation::default()).unwrap();
    let store = store_path.to_str().unwrap();
    let snapshot = worker::refresh_store_at(&installed_worker, store, &control)
        .unwrap()
        .unwrap()
        .snapshot
        .unwrap();
    let (anchor, _) = beamcraft_ui::edit::feature_pick(
        &snapshot,
        &beamcraft_ui::edit::Ray {
            origin: [45.0, 35.0, 100.0],
            direction: [0.0, 0.0, -1.0],
        },
    )
    .unwrap()
    .unwrap();
    worker::create_annotation_at(
        &installed_worker,
        CreatePlacement {
            store: store_path.clone(),
            name: "Leader".into(),
            placement: AnnotationPlacement::Leader {
                anchor,
                text: "Plate edge".into(),
                end_mm: [85.0, 68.0, 10.0],
            },
        },
        &control,
    )
    .unwrap();
    let overlay = worker::annotations_at(&installed_worker, store, &control).unwrap();
    let [record] = overlay.rows.as_slice() else {
        panic!("one placed annotation expected")
    };
    assert_eq!(record.status, "current");
    assert_eq!(record.hosts, [id]);
    assert_eq!(record.text.as_deref(), Some("Plate edge"));
    let render_store = |name| {
        let path = root.join(name);
        let output = Command::new(&installed)
            .current_dir(&root)
            .env("PATH", &root)
            .args(["--store", store, "--screenshot", path.to_str().unwrap()])
            .args(["--width", "320", "--height", "240"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        image::open(path).unwrap().to_rgba8()
    };
    let with_annotation = render_store("with-annotation.png");
    worker::delete_element_at(
        &installed_worker,
        DeleteElement {
            store: store_path.clone(),
            id: ElementId::parse(&record.id).unwrap(),
            actor: None,
        },
        &control,
    )
    .unwrap();
    assert!(
        worker::annotations_at(&installed_worker, store, &control)
            .unwrap()
            .rows
            .is_empty()
    );
    assert_ne!(with_annotation, render_store("without-annotation.png"));
    std::fs::remove_dir_all(root).unwrap();
}

/// Two section stores connected into a third coordination store: their revisions are drawn
/// by the coordination view at the declared placements (issue 855). `screenshot-view`
/// reports the pinned elements and lists both connections as known; `export-view` reports
/// the same; a write aimed at a pinned element is read-only.
#[test]
fn connected_revisions_render_at_their_declared_placements() {
    use beamcraft_json::{Limits, decode};

    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("connected-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let km = root.join("km");
    let kmd = root.join("kmd");
    let coord = root.join("coord");
    for store in [&km, &kmd, &coord] {
        std::fs::create_dir_all(store).unwrap();
    }
    let (km, kmd, coord) = (
        km.to_str().unwrap(),
        kmd.to_str().unwrap(),
        coord.to_str().unwrap(),
    );
    let km_project = "019a7bf0-0000-7000-8000-00000000d001";
    let km_workspace = "019a7bf0-0000-7000-8000-00000000d101";
    let kmd_project = "019a7bf0-0000-7000-8000-00000000d002";
    let kmd_workspace = "019a7bf0-0000-7000-8000-00000000d102";
    let coord_project = "019a7bf0-0000-7000-8000-00000000d003";
    let coord_workspace = "019a7bf0-0000-7000-8000-00000000d103";
    let km_plate = "019a7bf0-0000-7000-8000-00000000d201";
    let kmd_plate = "019a7bf0-0000-7000-8000-00000000d202";
    let km_connection = "019a7bf0-0000-7000-8000-00000000d401";
    let kmd_connection = "019a7bf0-0000-7000-8000-00000000d402";

    let run = |args: &[&str]| run_expect_success(&cli, args);
    let json = |args: &[&str]| decode(&run(args), &Limits::DEFAULT).unwrap();
    // Two small section stores: a yellow plate each, at different own placements.
    run(&[
        "create-plate",
        "--store",
        km,
        "--project-id",
        km_project,
        "--workspace-id",
        km_workspace,
        "--new-id",
        km_plate,
        "--width",
        "1000",
        "--length",
        "500",
        "--thickness",
        "10",
        "--translation",
        "500,250,0",
    ]);
    run(&[
        "create-plate",
        "--store",
        kmd,
        "--project-id",
        kmd_project,
        "--workspace-id",
        kmd_workspace,
        "--new-id",
        kmd_plate,
        "--width",
        "800",
        "--length",
        "400",
        "--thickness",
        "8",
        "--translation",
        "1000,0,0",
    ]);
    let head = |store: &str| {
        let opened = json(&["open-revision", "--store", store]);
        let revision = opened
            .get("revision_id")
            .unwrap()
            .string()
            .unwrap()
            .to_owned();
        (
            revision,
            opened
                .get("project_id")
                .unwrap()
                .string()
                .unwrap()
                .to_owned(),
        )
    };
    let (km_revision, _) = head(km);
    let (kmd_revision, _) = head(kmd);
    // The coordination store connects both pinned revisions with declared alignments, one
    // translation apart.
    run(&[
        "connect-project",
        "--store",
        coord,
        "--project-id",
        coord_project,
        "--workspace-id",
        coord_workspace,
        "--source-store",
        km,
        "--source-project",
        km_project,
        "--source-revision",
        &km_revision,
        "--connection-id",
        km_connection,
        "--label",
        "KM pinned",
        "--translation",
        "0,0,0",
        "--orientation",
        "0,0,0,1",
    ]);
    run(&[
        "connect-project",
        "--store",
        coord,
        "--project-id",
        coord_project,
        "--workspace-id",
        coord_workspace,
        "--source-store",
        kmd,
        "--source-project",
        kmd_project,
        "--source-revision",
        &kmd_revision,
        "--connection-id",
        kmd_connection,
        "--label",
        "KMD pinned",
        "--translation",
        "3000,0,0",
        "--orientation",
        "0,0,0.7071067811865476,0.7071067811865476",
    ]);

    // The screenshot reports both pinned elements and both connections as drawn.
    let shot = root.join("connected.png");
    let reply = json(&[
        "screenshot-view",
        "--store",
        coord,
        "--out",
        shot.to_str().unwrap(),
    ]);
    assert_eq!(reply.get("elements").unwrap().unsigned().unwrap(), 2);
    assert!(reply.get("warning").is_err(), "{reply:?}");
    let connections = reply.get("connections").unwrap().array().unwrap();
    assert_eq!(connections.len(), 2);
    for (connection, id) in connections.iter().zip([km_connection, kmd_connection]) {
        assert_eq!(connection.get("id").unwrap().string().unwrap(), id);
        assert_eq!(
            connection.get("alignment").unwrap().string().unwrap(),
            "known"
        );
        assert!(connection.get("drawn").unwrap().boolean().unwrap());
        assert_eq!(connection.get("elements").unwrap().unsigned().unwrap(), 1);
    }
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    // The picture shows both declared placements apart: each half of the fitted frame holds
    // its own plate, so an identity collapse of the second placement cannot pass.
    let rgba = image::open(&shot).unwrap().to_rgba8();
    let yellow = |range: std::ops::Range<u32>| {
        let mut count = 0;
        for y in 0..rgba.height() {
            for x in range.clone() {
                let [r, _, b, _] = rgba.get_pixel(x, y).0;
                if r > 50 && r > b + 30 {
                    count += 1;
                }
            }
        }
        count
    };
    let width = rgba.width();
    assert!(yellow(0..width / 2) > 1_000, "left placement missing");
    assert!(yellow(width / 2..width) > 1_000, "right placement missing");

    // The export reports the same picture facts from the same inspection, and its bundle
    // pins the independently computed placements (issue 855 review): the KMD plate's own
    // placement (1000, 0, 0) under the connection's quarter turn about Z composes to
    // (3000, 1000, 0) — the reversed order would give (4000, 0, 0) and an ignored
    // orientation (0, 0, 0).
    let bundle = root.join("view.bundle");
    let reply = json(&[
        "export-view",
        "--store",
        coord,
        "--out",
        bundle.to_str().unwrap(),
    ]);
    assert_eq!(reply.get("elements").unwrap().string().unwrap(), "2");
    let connections = reply.get("connections").unwrap().array().unwrap();
    assert_eq!(connections.len(), 2);
    assert_eq!(
        connections[1].get("alignment").unwrap().string().unwrap(),
        "known"
    );
    assert!(connections[1].get("drawn").unwrap().boolean().unwrap());
    {
        use beamcraft_engine::{Limits as ViewLimits, ViewSnapshot};
        use beamcraft_model::id::ElementId;
        let snapshot =
            ViewSnapshot::from_bundle(&std::fs::read(&bundle).unwrap(), &ViewLimits::default())
                .unwrap();
        let half = core::f64::consts::FRAC_1_SQRT_2;
        let mut checked = 0;
        for element in snapshot.elements() {
            let expected = match element.id {
                id if id == ElementId::parse(km_plate).unwrap() => {
                    ([500.0, 250.0, 0.0], [0.0, 0.0, 0.0, 1.0])
                }
                id if id == ElementId::parse(kmd_plate).unwrap() => {
                    ([3000.0, 1000.0, 0.0], [0.0, 0.0, half, half])
                }
                _ => continue,
            };
            let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
            for (got, want) in element.placement_mm.iter().zip(expected.0.iter()) {
                assert!(
                    near(*got, *want),
                    "{} placement {got} != {want}",
                    element.id
                );
            }
            for (got, want) in element.orientation_xyzw.iter().zip(expected.1.iter()) {
                assert!(
                    near(*got, *want),
                    "{} orientation {got} != {want}",
                    element.id
                );
            }
            checked += 1;
        }
        assert_eq!(checked, 2, "both pinned elements must be in the bundle");
    }

    // A pinned element is read-only: the refusal names the coordination ownership, never a
    // local miss.
    let output = Command::new(&cli)
        .args([
            "update-element",
            "--store",
            coord,
            "--id",
            kmd_plate,
            "--translation",
            "1,1,1",
        ])
        .output()
        .unwrap();
    let body = decode(&output.stdout, &Limits::DEFAULT).unwrap();
    assert_eq!(output.status.code(), Some(2), "{body:?}");
    assert_eq!(
        body.get("code").unwrap().string().unwrap(),
        "FOREIGN_READ_ONLY"
    );
    std::fs::remove_dir_all(root).unwrap();
}

/// A connection without an alignment is an explicit unavailable state (issue 855): the reply
/// lists it as `unknown` and nothing is drawn for it — the frame stays empty and says so.
#[test]
fn a_connection_without_alignment_is_listed_unknown_and_draws_nothing() {
    use beamcraft_json::{Limits, decode};

    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("unknown-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("source");
    let coord = root.join("coord");
    for store in [&source, &coord] {
        std::fs::create_dir_all(store).unwrap();
    }
    let (source, coord) = (source.to_str().unwrap(), coord.to_str().unwrap());
    let source_project = "019a7bf0-0000-7000-8000-00000000d002";
    let source_workspace = "019a7bf0-0000-7000-8000-00000000d102";
    let coord_project = "019a7bf0-0000-7000-8000-00000000d003";
    let coord_workspace = "019a7bf0-0000-7000-8000-00000000d103";
    let connection = "019a7bf0-0000-7000-8000-00000000d402";

    let run = |args: &[&str]| run_expect_success(&cli, args);
    let json = |args: &[&str]| decode(&run(args), &Limits::DEFAULT).unwrap();
    run(&[
        "create-plate",
        "--store",
        source,
        "--project-id",
        source_project,
        "--workspace-id",
        source_workspace,
        "--width",
        "800",
        "--length",
        "400",
        "--thickness",
        "8",
    ]);
    let opened = json(&["open-revision", "--store", source]);
    let revision = opened
        .get("revision_id")
        .unwrap()
        .string()
        .unwrap()
        .to_owned();
    // No --translation and no --orientation: the alignment is unknown on purpose.
    run(&[
        "connect-project",
        "--store",
        coord,
        "--project-id",
        coord_project,
        "--workspace-id",
        coord_workspace,
        "--source-store",
        source,
        "--source-project",
        source_project,
        "--source-revision",
        &revision,
        "--connection-id",
        connection,
        "--label",
        "Unaligned",
    ]);

    let shot = root.join("unknown.png");
    let reply = json(&[
        "screenshot-view",
        "--store",
        coord,
        "--out",
        shot.to_str().unwrap(),
    ]);
    assert_eq!(reply.get("elements").unwrap().unsigned().unwrap(), 0);
    assert_eq!(
        reply.get("warning").unwrap().string().unwrap(),
        "the frame holds none of the model: every pixel is the background colour"
    );
    let connections = reply.get("connections").unwrap().array().unwrap();
    assert_eq!(connections.len(), 1);
    assert_eq!(
        connections[0].get("id").unwrap().string().unwrap(),
        connection
    );
    assert_eq!(
        connections[0].get("alignment").unwrap().string().unwrap(),
        "unknown"
    );
    assert_eq!(
        connections[0].get("elements").unwrap().unsigned().unwrap(),
        0
    );
    assert_eq!(reply.get("lit_pixels").unwrap().unsigned().unwrap(), 0);
    std::fs::remove_dir_all(root).unwrap();
}

/// A repeated placement of one source is a distinct connection (F12 PC-ID-002) and must not
/// refuse the view: the first occurrence draws, the second is listed as known-alignment but
/// `drawn: false` with 0 elements (issue 855 review), and the store stays inspectable.
#[test]
fn a_repeated_source_placement_is_listed_not_drawn_and_the_store_stays_inspectable() {
    use beamcraft_json::{Limits, decode};

    let Some(cli) = support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))) else {
        panic!("the beamcraft CLI is required next to the beamcraft-ui binary");
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("screenshot-tests")
        .join(format!("repeated-{}", support::boot_nonce()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("source");
    let coord = root.join("coord");
    for store in [&source, &coord] {
        std::fs::create_dir_all(store).unwrap();
    }
    let (source, coord) = (source.to_str().unwrap(), coord.to_str().unwrap());
    let source_project = "019a7bf0-0000-7000-8000-00000000d001";
    let source_workspace = "019a7bf0-0000-7000-8000-00000000d101";
    let coord_project = "019a7bf0-0000-7000-8000-00000000d003";
    let coord_workspace = "019a7bf0-0000-7000-8000-00000000d103";
    let first = "019a7bf0-0000-7000-8000-00000000d401";
    let second = "019a7bf0-0000-7000-8000-00000000d402";

    let run = |args: &[&str]| run_expect_success(&cli, args);
    let json = |args: &[&str]| decode(&run(args), &Limits::DEFAULT).unwrap();
    run(&[
        "create-plate",
        "--store",
        source,
        "--project-id",
        source_project,
        "--workspace-id",
        source_workspace,
        "--width",
        "800",
        "--length",
        "400",
        "--thickness",
        "8",
    ]);
    let opened = json(&["open-revision", "--store", source]);
    let revision = opened
        .get("revision_id")
        .unwrap()
        .string()
        .unwrap()
        .to_owned();
    for (id, at) in [(first, "0,0,0"), (second, "3000,0,0")] {
        run(&[
            "connect-project",
            "--store",
            coord,
            "--project-id",
            coord_project,
            "--workspace-id",
            coord_workspace,
            "--source-store",
            source,
            "--source-project",
            source_project,
            "--source-revision",
            &revision,
            "--connection-id",
            id,
            "--label",
            "again",
            "--translation",
            at,
            "--orientation",
            "0,0,0,1",
        ]);
    }

    let shot = root.join("repeated.png");
    let reply = json(&[
        "screenshot-view",
        "--store",
        coord,
        "--out",
        shot.to_str().unwrap(),
    ]);
    assert_eq!(reply.get("elements").unwrap().unsigned().unwrap(), 1);
    assert!(reply.get("warning").is_err(), "{reply:?}");
    let connections = reply.get("connections").unwrap().array().unwrap();
    assert_eq!(connections.len(), 2);
    let drawn = |c: &beamcraft_json::Json| {
        (
            c.get("drawn").unwrap().boolean().unwrap(),
            c.get("elements").unwrap().unsigned().unwrap(),
            c.get("alignment").unwrap().string().unwrap().to_owned(),
        )
    };
    assert_eq!(drawn(&connections[0]), (true, 1, "known".to_owned()));
    assert_eq!(drawn(&connections[1]), (false, 0, "known".to_owned()));
    assert!(reply.get("lit_pixels").unwrap().unsigned().unwrap() > 200);
    // The export reports the same explicit state and the first drawn occurrence.
    let bundle = root.join("view.bundle");
    let reply = json(&[
        "export-view",
        "--store",
        coord,
        "--out",
        bundle.to_str().unwrap(),
    ]);
    assert_eq!(reply.get("elements").unwrap().string().unwrap(), "1");
    let connections = reply.get("connections").unwrap().array().unwrap();
    assert!(connections[0].get("drawn").unwrap().boolean().unwrap());
    assert!(!connections[1].get("drawn").unwrap().boolean().unwrap());
    assert_eq!(
        connections[1].get("elements").unwrap().unsigned().unwrap(),
        0
    );
    std::fs::remove_dir_all(root).unwrap();
}
