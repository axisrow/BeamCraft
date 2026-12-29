// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `beamcraft-ui [--config-dir DIR]` opens the model library. Its sidebar
//! contains the local account and environment settings. The chosen model opens in the same
//! window (see `beamcraft_ui::start`).
//! `beamcraft-ui --store ROOT` opens the window on the published revision;
//! `--actor-id UUID` records that author on its edits.
//! `beamcraft-ui --workspace DIR` opens it on a personal workspace (a store made by
//! `beamcraft create-workspace`), which also enables undo and redo. Adding `--published ROOT`
//! (the store the workspace was forked from) enables Publish (`beamcraft publish-workspace`).
//! `beamcraft-ui --source FILE` opens the window on a received IFC file, read-only: the same
//! display bundle `screenshot-view --source` renders (issue 605), shown like a store's head —
//! orbit, fit, pick — with the picked body's IFC facts in the properties panel and nothing
//! written anywhere; `--source FILE --screenshot FILE` renders one headless frame instead.
//! `beamcraft-ui --store ROOT --metrics FRAMES [--width W] [--height H]` renders the
//! same snapshot offscreen, headless, and prints baseline GPU metrics as one JSON object.
//! `beamcraft-ui --synthetic COUNT --metrics FRAMES [--width W] [--height H]` measures the engine
//! snapshot of COUNT synthetic kernel plates instead of a store (labelled `synthetic` in the
//! output); it exists for scale baselines a store cannot reach yet.
//! `beamcraft-ui --store ROOT --screenshot FILE [--width W] [--height H] [--yaw RAD]
//! [--pitch RAD] [--projection perspective|ortho] [--zoom EXP] [--pan MM,MM]
//! [--colour-set TEXT] [--background light|dark] [--grids true|false]` renders the
//! store's published head once offscreen with the camera fitted over the whole scene and its
//! project grids, paints the grid lines and labels like the window (issue 543; `--grids false`
//! leaves them out), and writes
//! `FILE` as a PNG (created new, never overwritten), printing one JSON summary; `--yaw` and
//! `--pitch` (radians, `pitch` above the horizon) point the fitted camera from another
//! direction, `--projection ortho` switches to the orthographic projection, `--zoom EXP` is
//! the logarithmic zoom (frame lengths scale by e to its power, range -10 to 10) and
//! `--pan MM,MM` shifts the fitted target in screen-plane millimetres, +X to the right and
//! +Y up;
//! `--colour-set` names a built-in set (`Catalogue`, the default, or `Part classes`) or a
//! colour-sets file holding exactly one set of its own, and `--background light` renders over
//! a light paper tone instead of the dark clear colour (issue 537).
//! `--samples 1|4` overrides the viewport's MSAA default (4x on a hardware adapter that supports
//! it, 1x on a software one) in the window, in `--metrics` and in `--screenshot`.
//! `... --perf-run PLAN` opens the window as above, runs the scripted measurement `PLAN` in it
//! (see `beamcraft_ui::perf`), prints its report as one JSON object and closes; the exit status
//! is 1 when a phase failed.

use beamcraft_engine::synthetic::plate_scene;
use beamcraft_engine::{Limits, Representation, ViewPin, ViewSnapshot};
use beamcraft_host::control::Cancellation;
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;
use beamcraft_ui::app::{App, Source, load_icon};
use beamcraft_ui::scene::Scene;
use beamcraft_ui::shell::Shell;
use beamcraft_ui::stats::Stats;
use beamcraft_ui::{Error, colour_sets, exit, json_string, metrics, perf, screenshot, source};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

fn usage() -> Error {
    Error::Input(
        "usage: beamcraft-ui [--config-dir DIR] [--samples 1|4] (start page) | beamcraft-ui (--store ROOT | --workspace DIR [--published ROOT] | --source FILE [--screenshot FILE]) [--actor-id UUID] [--config-dir DIR] [--samples 1|4] [--metrics FRAMES [--width W] [--height H] | --screenshot FILE [--width W] [--height H] [--yaw RAD] [--pitch RAD] [--projection perspective|ortho] [--zoom EXP] [--pan MM,MM] [--colour-set TEXT] [--background light|dark] [--grids true|false] | --window-shot FILE.png | --perf-run PLAN] | --self-test FILE.json | --synthetic COUNT --metrics FRAMES [--samples 1|4]",
    )
}

fn options() -> Result<BTreeMap<String, String>, Error> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .take(29)
        .map(|a| a.into_string().map_err(|_| usage()))
        .collect::<Result<_, _>>()?;
    if !args.len().is_multiple_of(2) || args.len() > 28 {
        return Err(usage());
    }
    let mut map = BTreeMap::new();
    for pair in args.chunks(2) {
        let [key, value] = pair else {
            return Err(usage());
        };
        let known = matches!(
            key.as_str(),
            "--store"
                | "--source"
                | "--workspace"
                | "--published"
                | "--metrics"
                | "--width"
                | "--height"
                | "--synthetic"
                | "--perf-run"
                | "--samples"
                | "--screenshot"
                | "--expected-manifest-digest"
                | "--yaw"
                | "--pitch"
                | "--projection"
                | "--zoom"
                | "--pan"
                | "--colour-set"
                | "--background"
                | "--grids"
                | "--config-dir"
                | "--actor-id"
                | "--window-shot"
                | "--self-test"
        );
        if !known || value.len() > 4096 || map.insert(key.clone(), value.clone()).is_some() {
            return Err(usage());
        }
    }
    Ok(map)
}

fn number(map: &BTreeMap<String, String>, key: &str, default: u32) -> Result<u32, Error> {
    map.get(key)
        .map_or(Ok(default), |v| v.parse().map_err(|_| usage()))
}

/// What a run printed and its exit status, or `None` for a window that just closed.
fn run() -> Result<Option<(String, u8)>, Error> {
    let map = options()?;
    let expected_manifest = map
        .get("--expected-manifest-digest")
        .map(|digest| digest.parse::<ContentDigest>())
        .transpose()
        .map_err(|_| usage())?;
    if expected_manifest.is_some()
        && (!map.contains_key("--store")
            || !map.contains_key("--screenshot")
            || map.contains_key("--metrics")
            || map.contains_key("--synthetic")
            || map.contains_key("--colour-set"))
    {
        return Err(usage());
    }
    // The scripted check of the view workflow runs on the window's state alone, without a window.
    if let Some(path) = map.get("--self-test") {
        if map.len() != 1 {
            return Err(usage());
        }
        let report = beamcraft_ui::selftest::run();
        let bytes = report
            .encode(&beamcraft_json::Limits::DEFAULT)
            .map_err(|_| Error::Input("the self-test report does not encode"))?;
        let path = PathBuf::from(path);
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(Error::Io)?;
        }
        std::fs::write(&path, &bytes).map_err(Error::Io)?;
        let passed = !String::from_utf8_lossy(&bytes).contains("\"passed\":false");
        return Ok(Some((
            String::from_utf8_lossy(&bytes).into_owned(),
            if passed { 0 } else { 1 },
        )));
    }
    // The window's own picture after it settled (the start page or a model), unlike
    // `--screenshot`, which renders the model alone.
    if let Some(path) = map.get("--window-shot") {
        if map.contains_key("--metrics")
            || map.contains_key("--perf-run")
            || map.contains_key("--screenshot")
        {
            return Err(usage());
        }
        let _ = SHOT.set((
            PathBuf::from(path),
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        ));
    }
    // One window, one set of counters; shared with its worker threads (see beamcraft_ui::stats).
    let stats = Arc::new(Stats::default());
    let samples = map
        .get("--samples")
        .map(|v| match v.as_str() {
            "1" => Ok(1),
            "4" => Ok(4),
            _ => Err(usage()),
        })
        .transpose()?;
    if map.contains_key("--synthetic") {
        if map.contains_key("--store")
            || !map.contains_key("--metrics")
            || map.contains_key("--perf-run")
        {
            return Err(usage());
        }
        let count = number(&map, "--synthetic", 1)?;
        let frames = number(&map, "--metrics", 300)?;
        let size = [
            number(&map, "--width", 1280)?,
            number(&map, "--height", 800)?,
        ];
        let pin = ViewPin::new(
            Sha256::digest(b"synthetic").map_err(|_| Error::Input("digest"))?,
            0,
        );
        let snapshot = ViewSnapshot::build(pin, plate_scene(count, false)?, &Limits::default())?;
        let scene = Scene::from_snapshot(&snapshot, Representation::Full)?;
        let json = metrics::measure(&scene, frames, size, samples, &stats)?.to_json();
        let json = json.replacen(
            "\"outcome\":\"viewport_metrics\"",
            "\"outcome\":\"viewport_metrics\",\"source\":\"synthetic\"",
            1,
        );
        return Ok(Some((json, 0)));
    }
    // A workspace is a store of its own: the window shows and edits it, and undo and redo act on it.
    let workspace = map.get("--workspace").map(PathBuf::from);
    let published = map.get("--published").map(PathBuf::from);
    if published.is_some() && workspace.is_none() {
        return Err(usage());
    }
    // A received IFC file is read-only display input: with `--screenshot` one headless frame,
    // without it the window opens on the file and writes nowhere. It never combines with a
    // store or a workspace, and the write-carrying options an edit needs are refused: the
    // window of a source file cannot edit what it shows (issue 614).
    let ifc_source = map.get("--source").map(PathBuf::from);
    if let Some(source) = &ifc_source
        && (map.contains_key("--store")
            || map.contains_key("--workspace")
            || map.contains_key("--published")
            || map.contains_key("--actor-id")
            || map.contains_key("--perf-run")
            || source.as_os_str().is_empty())
    {
        return Err(usage());
    }
    let config_dir = map.get("--config-dir").map(PathBuf::from);
    let store = match (map.get("--store"), &workspace, &ifc_source) {
        (Some(store), None, _) => Some(PathBuf::from(store)),
        (None, Some(dir), _) => Some(dir.clone()),
        // A `--source` window sits in front of the file: its path rides `Source` as the
        // `ifc_source` and never as a store, and the read-only gates keep every store query
        // away from it.
        (None, None, Some(file)) => Some(file.clone()),
        // No model named: the window opens on the start page.
        (None, None, None)
            if !map.contains_key("--metrics")
                && !map.contains_key("--perf-run")
                && !map.contains_key("--screenshot")
                && !map.contains_key("--actor-id") =>
        {
            exit::set_interactive(SHOT.get().is_none());
            start_page(config_dir, samples, stats)?;
            return shot_reply();
        }
        _ => return Err(usage()),
    };
    // Issue 616: a regular file is not a store root, and the CLI would reject the export
    // only after the window is up. Failing here, before any window, keeps the launch from
    // looking successful with the reason buried in the status bar; a `--source` file rides
    // `ifc_source` and is exempt.
    if ifc_source.is_none()
        && let Some(rejected) = store.as_deref().and_then(source::file_store_root)
    {
        return Err(rejected);
    }
    if map.contains_key("--metrics") {
        if map.contains_key("--perf-run")
            || map.contains_key("--screenshot")
            || map.contains_key("--yaw")
            || map.contains_key("--pitch")
            || map.contains_key("--grids")
            || config_dir.is_some()
            || ifc_source.is_some()
        {
            return Err(usage());
        }
        let frames = number(&map, "--metrics", 300)?;
        let size = [
            number(&map, "--width", 1280)?,
            number(&map, "--height", 800)?,
        ];
        let snapshot = source::load_store(store.as_deref().ok_or_else(usage)?)?;
        let scene = Scene::from_snapshot(&snapshot, Representation::Full)?;
        return Ok(Some((
            metrics::measure(&scene, frames, size, samples, &stats)?.to_json(),
            0,
        )));
    }
    if let Some(out) = map.get("--screenshot") {
        if map.contains_key("--perf-run")
            || map.contains_key("--actor-id")
            || config_dir.is_some()
            || workspace.is_some()
            || published.is_some()
        {
            return Err(usage());
        }
        let size = [
            number(&map, "--width", 1280)?,
            number(&map, "--height", 800)?,
        ];
        let angles = match (map.get("--yaw"), map.get("--pitch")) {
            (None, None) => None,
            (yaw, pitch) => {
                let yaw: f32 = yaw
                    .map(|v| v.parse())
                    .transpose()
                    .map_err(|_| usage())?
                    .unwrap_or(0.0);
                let pitch: f32 = pitch
                    .map(|v| v.parse())
                    .transpose()
                    .map_err(|_| usage())?
                    .unwrap_or(0.0);
                if !yaw.is_finite()
                    || !pitch.is_finite()
                    || !(0.0..=1.52).contains(&pitch)
                    || yaw.abs() > 1e6
                {
                    return Err(usage());
                }
                Some((yaw, pitch))
            }
        };
        // `None` keeps the fitted orthographic default; both named projections switch.
        let ortho = match map.get("--projection").map(String::as_str) {
            None => None,
            Some("perspective") => Some(false),
            Some("ortho") => Some(true),
            Some(_) => return Err(usage()),
        };
        let zoom: f32 = map
            .get("--zoom")
            .map(|v| v.parse())
            .transpose()
            .map_err(|_| usage())?
            .unwrap_or(0.0);
        let pan = match map.get("--pan") {
            None => [0.0; 2],
            Some(text) => {
                let parts: Vec<f32> = text
                    .split(',')
                    .map(|v| v.parse())
                    .collect::<Result<_, _>>()
                    .map_err(|_| usage())?;
                let [x, y] = parts.as_slice() else {
                    return Err(usage());
                };
                if !x.is_finite() || !y.is_finite() {
                    return Err(usage());
                }
                [*x, *y]
            }
        };
        if !zoom.is_finite() || zoom.abs() > 10.0 {
            // The refusal names the scale and the range itself (issue 607): the whole usage
            // line says neither.
            return Err(Error::Input(
                "--zoom EXP is the logarithmic zoom: lengths in the frame scale by e to the power of EXP; the accepted range is -10 to 10",
            ));
        }
        let background = match map.get("--background").map(String::as_str) {
            None | Some("dark") => screenshot::Background::Dark,
            Some("light") => screenshot::Background::Light,
            Some(_) => return Err(usage()),
        };
        // The project grids ride the screenshot like the window's (issue 543); `--grids false`
        // leaves them out of both the picture and the fit. A source IFC file carries no
        // project grids: they belong to a store, so only the model is drawn and fitted. The
        // coordination connections of the head ride the reply (issue 855); a source file has
        // none.
        let (snapshot, grids, connections) = if let Some(source) = &ifc_source {
            if map.get("--grids").map(String::as_str) == Some("true") {
                return Err(usage());
            }
            (
                source::load_source(source)?,
                beamcraft_ui::grid::GridScene::default(),
                Vec::new(),
            )
        } else {
            let store = store.as_deref().ok_or_else(usage)?;
            let with_grids = match map.get("--grids").map(String::as_str) {
                None | Some("true") => true,
                Some("false") => false,
                Some(_) => return Err(usage()),
            };
            let view = source::load_screenshot_view(store, with_grids)?;
            (view.snapshot, view.grids, view.connections)
        };
        if let Some(expected) = expected_manifest
            && snapshot.pin().revision() != expected
        {
            return Err(Error::Rejected(beamcraft_ui::Rejection {
                code: ErrorCode::BaseRevisionMismatch.as_str().into(),
                message: "the loaded view differs from the checked task revision".into(),
                rule_id: None,
            }));
        }
        // The default catalogue colours ride the screenshot (issue 535): the same tints the
        // window gives a freshly opened model, evaluated by the window's own path. A
        // `--colour-set` names a built-in preset or a colour-sets file holding exactly one
        // set of its own (issue 537); the set is evaluated by the same path the window uses,
        // and a headless screenshot reads no colour-sets file on its own.
        let set = match map.get("--colour-set").map(String::as_str) {
            None | Some(colour_sets::CATALOGUE_SET_NAME) => colour_sets::catalogue_set(),
            Some(colour_sets::CLASS_SET_NAME) => colour_sets::class_set(),
            Some(path) => {
                let bytes = std::fs::read(path)
                    .map_err(|_| Error::Input("the colour-sets file could not be read"))?;
                let sets = colour_sets::Sets::decode(&bytes).map_err(Error::Input)?;
                let mut own = sets.list().iter().filter(|set| {
                    set.name != colour_sets::CATALOGUE_SET_NAME
                        && set.name != colour_sets::CLASS_SET_NAME
                });
                let Some(set) = own.next().cloned() else {
                    return Err(Error::Input(
                        "a colour-sets file must hold exactly one set of its own",
                    ));
                };
                if own.next().is_some() {
                    return Err(Error::Input(
                        "a colour-sets file must hold exactly one set of its own",
                    ));
                }
                set
            }
        };
        // The catalogue preset is the snapshot's own kinds: derived, not evaluated (the same
        // shift the window made for issue 562 items 20 and 34). Every other set evaluates on
        // the store head the way the window does, and a headless screenshot reads no
        // colour-sets file on its own. A source file has no store to evaluate against, so
        // only the catalogue preset rides its picture.
        if ifc_source.is_some() && set.name != colour_sets::CATALOGUE_SET_NAME {
            return Err(usage());
        }
        let overlay = if set.name == colour_sets::CATALOGUE_SET_NAME {
            colour_sets::catalogue_overlay(snapshot.elements())
        } else {
            colour_sets::evaluate(
                &source::worker_executable()?,
                store.as_deref().ok_or_else(usage)?,
                &set,
                Some(snapshot.pin().revision()),
                &Cancellation::default(),
            )
            .map_err(|error| {
                Error::Rejected(beamcraft_ui::Rejection {
                    // The screenshot entry point reports an unusable set as invalid input.
                    code: "INVALID_ARGUMENT".to_owned(),
                    message: format!("{}: {}", error.code, error.message),
                    rule_id: None,
                })
            })?
        };
        // Errors are red over any set, as in the window.
        let overlay =
            colour_sets::Overlay::with_faults(Some(&overlay), grids.bolt_faults.keys().copied());
        let scene = Scene::from_snapshot_showing(
            &snapshot,
            Representation::Full,
            &BTreeSet::new(),
            overlay.as_deref(),
            beamcraft_engine::KindFilter::SHOW_ALL,
        )?;
        // The resolved D06 annotations ride the screenshot like the grid guides (issue 562
        // item 37): the same annotation query the window's panel runs, painted by the
        // same painter. A store without annotations or a failed query renders without
        // them; a source file has no store to query, so it renders without them.
        // A checked screenshot omits them (contract 14.1): the loader reads the head and
        // only a token match keeps the rows, so a view pinned to an older manifest stays
        // reproducible without head-side annotations.
        let annotations = if ifc_source.is_some() || expected_manifest.is_some() {
            Vec::new()
        } else {
            beamcraft_ui::app::annotation_panel::load(store.as_deref().ok_or_else(usage)?)
                .ok()
                .filter(|view| view.token == snapshot.token().as_str())
                .map(|view| view.rows)
                .unwrap_or_default()
        };
        let saved = screenshot::capture(
            &scene,
            &grids,
            Path::new(out),
            size,
            samples,
            &screenshot::CameraPose {
                angles,
                ortho,
                zoom,
                pan,
            },
            background,
            &annotations,
            &stats,
            &connections,
        )?
        .to_json();
        return Ok(Some((saved, 0)));
    }
    let plan = map.get("--perf-run").map(|p| perf::parse(p)).transpose()?;
    let (report, reports) = std::sync::mpsc::channel();
    let source = Source {
        // Every path that reaches the window named a store or a workspace, or a received IFC
        // file: the file rides `ifc_source` and `store` keeps its path unused, because the
        // window of a source file writes nowhere and reads nothing through the store.
        store: store.ok_or_else(usage)?,
        workspace,
        published,
        ifc_source,
        samples,
        actor: map.get("--actor-id").cloned(),
        environment: None,
        author: None,
        config_dir,
    };
    let perf_run = plan.is_some();
    // The exit line is this window's reply only when no scripted reply replaces it: a perf run
    // prints its report, a `--window-shot` run prints `screenshot_saved` (issue 849).
    exit::set_interactive(!perf_run && SHOT.get().is_none());
    window(
        egui::ViewportBuilder::default().with_inner_size([1400.0, 900.0]),
        Box::new(move |cc| {
            let perf = plan.map(|phases| (phases, report));
            Ok(Box::new(App::with_perf_run(cc, source, perf, stats)?))
        }),
    )?;
    if !perf_run {
        return shot_reply();
    }
    match reports.try_recv() {
        Ok((json, ok)) => Ok(Some((json, if ok { 0 } else { 1 }))),
        Err(_) => Err(Error::Input(
            "the window closed before the perf run finished",
        )),
    }
}

/// The window opened without a model: the start page, then the model chosen on it.
fn start_page(
    config_dir: Option<PathBuf>,
    samples: Option<u32>,
    stats: Arc<Stats>,
) -> Result<Option<(String, u8)>, Error> {
    window(
        egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([1100.0, 680.0]),
        Box::new(move |cc| Ok(Box::new(Shell::new(cc, config_dir, samples, stats)))),
    )?;
    Ok(None)
}

/// The `--window-shot FILE` of this run: the file and where its outcome lands.
static SHOT: std::sync::OnceLock<(PathBuf, beamcraft_ui::capture::Outcome)> =
    std::sync::OnceLock::new();

/// The reply of a `--window-shot` run once its window closed.
fn shot_reply() -> Result<Option<(String, u8)>, Error> {
    let Some((path, outcome)) = SHOT.get() else {
        return Ok(None);
    };
    let result = outcome.lock().ok().and_then(|mut o| o.take());
    match result {
        Some(Ok(())) => Ok(Some((
            format!(
                "{{\"outcome\":\"screenshot_saved\",\"path\":{},\"frames\":{}}}",
                json_string(&path.to_string_lossy()),
                beamcraft_ui::capture::FRAMES
            ),
            0,
        ))),
        Some(Err(message)) => Err(Error::Graphics(message)),
        None => Err(Error::Graphics(
            "the window closed before its picture was taken".into(),
        )),
    }
}

/// Runs one native window until it closes.
fn window(viewport: egui::ViewportBuilder, create: eframe::AppCreator<'_>) -> Result<(), Error> {
    let create: eframe::AppCreator<'_> = match SHOT.get() {
        Some((path, outcome)) => {
            let (path, outcome) = (path.clone(), std::sync::Arc::clone(outcome));
            Box::new(move |cc| {
                let inner = create(cc)?;
                Ok(Box::new(beamcraft_ui::capture::Capture::new(
                    inner, path, outcome,
                )))
            })
        }
        None => create,
    };
    let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends =
        wgpu::Backends::DX12 | wgpu::Backends::VULKAN | wgpu::Backends::METAL;
    // The wireframe draws the meshes' feature edges as plain lines, so no optional device
    // feature is needed.
    setup.device_descriptor = std::sync::Arc::new(|_adapter| wgpu::DeviceDescriptor {
        label: Some("BeamCraft viewport"),
        ..Default::default()
    });
    let viewport = viewport.with_title("BeamCraft").with_icon(load_icon());
    // The window controls are always the operating system's own. macOS keeps its traffic
    // lights over a transparent title bar, with our header drawn under them; Windows and Linux
    // keep their native title bar and its controls above our header.
    let viewport = viewport.with_decorations(true);
    #[cfg(target_os = "macos")]
    let viewport = viewport
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    // The Wayland app ID and X11 window class match the desktop entry `install-linux.sh`
    // registers, so the running window groups with its launcher and shows its icon.
    #[cfg(target_os = "linux")]
    let viewport = viewport.with_app_id("com.apibim.BeamCraft");
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: eframe::WgpuConfiguration {
            wgpu_setup: setup.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    // Window-system libraries are loaded at run time by third-party crates, which panic when one
    // is missing; report that as an error instead of crashing.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        eframe::run_native("BeamCraft", options, create)
    }))
    .map_err(|_| {
        Error::Graphics("the window could not be created (missing window-system library?)".into())
    })?
    .map_err(|e| Error::Graphics(e.to_string()))
}

fn main() -> ExitCode {
    // The window reads layers in this process through `session` (environments, foreign layers),
    // so the steel discipline joins the platform registry first, as in the CLI.
    steel::layer::install();
    match run() {
        Ok(Some((json, code))) => {
            println!("{json}");
            ExitCode::from(code)
        }
        // The interactive window ended normally: its last stdout line tells a launcher whether
        // the user quit, so a quiet exit (code 0, no line) cannot be mistaken for anything
        // (issue 849). `on_exit` printed it already when the teardown reached the app.
        Ok(None) => {
            if !exit::printed() {
                println!("{}", exit::exit_line());
            }
            ExitCode::SUCCESS
        }
        // Keep the model's diagnostic in the public screenshot reply.
        Err(Error::Rejected(r)) => {
            let code = json_string(&r.code);
            let message = json_string(&r.message);
            let diagnostics = r.rule_id.map_or_else(|| "[]".to_owned(), |rule| {
                format!(
                    "[{{\"rule_id\":{},\"severity\":\"error\",\"code\":{code},\"message\":{message}}}]",
                    json_string(&rule)
                )
            });
            println!(
                "{{\"outcome\":\"rejected\",\"code\":{code},\"message\":{message},\"diagnostics\":{diagnostics}}}",
            );
            ExitCode::from(2)
        }
        Err(e) => {
            let code = match e {
                Error::NoAdapter | Error::Graphics(_) => 3,
                _ => 2,
            };
            println!(
                "{{\"outcome\":\"rejected\",\"message\":{}}}",
                json_string(&e.to_string())
            );
            ExitCode::from(code)
        }
    }
}
