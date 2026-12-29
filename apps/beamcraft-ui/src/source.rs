// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Native source loading and refresh. The isolated model worker returns the accepted snapshot,
//! guides and catalogue from one verified inspection. The viewport revalidates bundle bytes.

use crate::Error;
use crate::perf::RefreshTiming;
use crate::scene::Scene;
use crate::tools::{Definitions, ToolError};
use beamcraft_engine::{Limits, Representation, SnapshotToken, ViewSnapshot};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::id::ElementId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The per-user base directory for application data, resolved from the environment lookup
/// `get`: `~/Library/Application Support` on macOS, `%APPDATA%` (then `%LOCALAPPDATA%`, then
/// the profile) on Windows, and `XDG_DATA_HOME` (absolute, else `~/.local/share`) elsewhere.
/// The lookup is a parameter so tests can fake the environment without touching the process.
fn default_base(get: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return get("HOME").map(|home| home.join("Library/Application Support"));
    }
    if cfg!(windows) {
        return get("APPDATA")
            .or_else(|| get("LOCALAPPDATA"))
            .or_else(|| get("USERPROFILE"));
    }
    let xdg = get("XDG_DATA_HOME").filter(|p| p.is_absolute());
    xdg.or_else(|| get("HOME").map(|home| home.join(".local/share")))
}

/// The per-user default data root of a launch without arguments: `<data>/BeamCraft`.
pub fn default_root() -> Result<PathBuf, Error> {
    default_base(|key| std::env::var_os(key).map(PathBuf::from))
        .map(|base| base.join("BeamCraft"))
        .ok_or(Error::Input("no home directory is set"))
}

/// The pinned view snapshot together with its model guides from the same worker read.
pub fn load_with_grids(store: &Path) -> Result<(ViewSnapshot, crate::grid::GridScene), Error> {
    let view = read_store_view(&worker_executable()?, store, true)?;
    let snapshot = ViewSnapshot::from_bundle(&view.bundle, &Limits::default())?;
    let guides = view
        .guides
        .ok_or(Error::Input("the worker returned no viewport guides"))?;
    let grids = crate::grid::GridScene::from_guides(guides).map_err(|error| {
        Error::Rejected(crate::Rejection {
            code: error.code,
            message: error.message,
            rule_id: None,
        })
    })?;
    Ok((snapshot, grids))
}

/// Loads a verified head for rendering, with the same deadline as the interactive viewport.
pub fn load_store(store: &Path) -> Result<ViewSnapshot, Error> {
    load_store_at(&worker_executable()?, store)
}

/// The pinned head, its grid guides and its coordination connections of one screenshot load.
pub struct ScreenshotView {
    /// The verified head snapshot.
    pub snapshot: ViewSnapshot,
    /// The project grids when asked for, else an empty scene.
    pub grids: crate::grid::GridScene,
    /// The coordination connections of the head, with whether each is drawn (issue 855).
    pub connections: Vec<beamcraft_commands::plate::ConnectionView>,
}

/// Loads a verified head for one screenshot, with its project grids and coordination
/// connections from the same worker read.
pub fn load_screenshot_view(store: &Path, with_grids: bool) -> Result<ScreenshotView, Error> {
    let view = read_store_view(&worker_executable()?, store, with_grids)?;
    let snapshot =
        ViewSnapshot::from_bundle(&view.bundle, &Limits::default()).map_err(Error::View)?;
    let grids = if with_grids {
        let guides = view
            .guides
            .ok_or(Error::Input("the worker returned no viewport guides"))?;
        crate::grid::GridScene::from_guides(guides).map_err(|error| {
            Error::Rejected(crate::Rejection {
                code: error.code,
                message: error.message,
                rule_id: None,
            })
        })?
    } else {
        crate::grid::GridScene::default()
    };
    Ok(ScreenshotView {
        snapshot,
        grids,
        connections: view.facts.connections,
    })
}

/// Loads a verified head through a supplied model worker.
pub fn load_store_at(executable: &Path, store: &Path) -> Result<ViewSnapshot, Error> {
    let view = read_store_view(executable, store, false)?;
    ViewSnapshot::from_bundle(&view.bundle, &Limits::default()).map_err(Error::View)
}

fn read_store_view(
    executable: &Path,
    store: &Path,
    include_guides: bool,
) -> Result<beamcraft_commands::worker::StoreView, Error> {
    let control = view_control()?;
    beamcraft_commands::worker::store_view_at(
        executable,
        &store.to_string_lossy(),
        include_guides,
        Some(&control),
    )
    .map_err(|error| {
        if error.code == beamcraft_model::ErrorCode::NotFound {
            Error::NoRevision
        } else {
            worker_error(error)
        }
    })
}

fn view_control() -> Result<beamcraft_host::control::Control, Error> {
    use beamcraft_host::control::{Cancellation, Control};
    Control::new(Some(120_000), Cancellation::default()).map_err(|error| worker_error(error.into()))
}

/// The pinned display snapshot of a read-only IFC source.
pub fn load_source(source: &Path) -> Result<ViewSnapshot, Error> {
    read_foreign_view(source, false)?
        .snapshot(&Limits::default())
        .map_err(worker_error)
}

pub use beamcraft_commands::ifc_view::ForeignBody;

fn worker_error(error: beamcraft_commands::worker::Failure) -> Error {
    Error::Rejected(crate::Rejection {
        code: error.code.as_str().to_owned(),
        message: error.message,
        rule_id: error.rule_id,
    })
}

fn read_foreign_view(
    source: &Path,
    include_bodies: bool,
) -> Result<beamcraft_commands::worker::ForeignView, Error> {
    let control = view_control()?;
    beamcraft_commands::worker::foreign_view_at(
        &worker_executable()?,
        &source.to_string_lossy(),
        include_bodies,
        Some(&control),
    )
    .map_err(worker_error)
}

#[cfg(not(test))]
/// Finds the installed model worker next to the application.
pub fn worker_executable() -> Result<PathBuf, Error> {
    beamcraft_host::worker::sibling_worker().map_err(|error| worker_error(error.into()))
}

#[cfg(test)]
/// Finds the model worker built alongside the application tests.
pub fn worker_executable() -> Result<PathBuf, Error> {
    // Cargo and nextest run this library's tests from the deps directory.
    let test_executable = std::env::current_exe().map_err(Error::Io)?;
    let name = format!("beamcraft-usd-worker{}", std::env::consts::EXE_SUFFIX);
    test_executable
        .ancestors()
        .skip(1)
        .map(|directory| directory.join(&name))
        .find(|path| path.is_file())
        .ok_or(Error::Input(
            "the worker binary is missing from the test build",
        ))
}

/// What one refresh of a received IFC file read: the scene as far as it differs from what
/// the window shows. A source file has no definitions, grids or store to query.
fn reload_parts(
    snapshot: ViewSnapshot,
    known: &Known,
    overlay: Option<&crate::colour_sets::Overlay>,
) -> Result<Refreshed, Error> {
    if known.token.as_ref() == Some(snapshot.token()) {
        return Ok(Refreshed::Unchanged);
    }
    let scene =
        Scene::from_snapshot_reusing(&snapshot, Representation::Full, &known.resident, overlay)?;
    Ok(Refreshed::New(Box::new((snapshot, scene))))
}

/// Refreshes a read-only IFC view and its body facts from one isolated read.
pub fn reload_source(
    source: &Path,
    known: &Known,
    overlay: Option<&crate::colour_sets::Overlay>,
) -> Reloaded {
    let started = Instant::now();
    let mut foreign = None;
    let scene = read_foreign_view(source, true).and_then(|view| {
        let snapshot = view.snapshot(&Limits::default()).map_err(worker_error)?;
        let refreshed = reload_parts(snapshot, known, overlay)?;
        if matches!(refreshed, Refreshed::New(_)) {
            foreign = Some(Ok(view.bodies));
        }
        Ok(refreshed)
    });
    Reloaded {
        scene,
        definitions: Ok(Definitions::default()),
        grids: Ok(crate::grid::GridScene::default()),
        foreign,
        timing: RefreshTiming {
            processes: 1,
            total_ms: started.elapsed().as_secs_f64() * 1000.0,
        },
    }
}

/// What the window already shows, so a refresh skips the work it would only repeat: the token
/// of the loaded snapshot and the meshes the device already holds (issue 26, finding 3).
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// The token of the loaded snapshot.
    pub token: Option<SnapshotToken>,
    /// Digests of the meshes on the device (see [`crate::render::Uploaded::resident`]).
    pub resident: BTreeSet<ContentDigest>,
}

/// The snapshot one refresh read.
#[derive(Debug)]
pub enum Refreshed {
    /// Another snapshot than the loaded one, and its scene; meshes the device already holds are
    /// not expanded again ([`Scene::from_snapshot_reusing`]).
    New(Box<(ViewSnapshot, Scene)>),
    /// The loaded snapshot again (the same token): there is nothing to build or upload.
    Unchanged,
}

/// Whether the store has no published revision yet.
pub fn is_no_revision(error: &Error) -> bool {
    matches!(error, Error::NoRevision)
}

/// The typed refusal for a store root that is a regular file (issue 616): the launch must
/// fail before any window opens, not open one with the reason buried in the status bar.
/// Directory and missing paths go to the store reader.
pub fn file_store_root(path: &Path) -> Option<Error> {
    if path.is_file() {
        Some(Error::Rejected(crate::Rejection {
            code: "INVALID_ARGUMENT".to_owned(),
            message:
                "the store root is a file and not a store; render an IFC file with --source FILE"
                    .to_owned(),
            rule_id: None,
        }))
    } else {
        None
    }
}
/// Everything one window refresh reads, gathered without a window or a GPU so it can run on a
/// worker thread: the accepted snapshot with its scene, and the store's definitions. The two
/// results are independent; one failing never hides the other.
pub struct Reloaded {
    /// The accepted snapshot and the scene built from it, as far as it differs from what the
    /// window shows.
    pub scene: Result<Refreshed, Error>,
    /// The profile and material definitions of the same store.
    pub definitions: Result<Definitions, ToolError>,
    /// Grid guides from the same pinned revision as the snapshot.
    pub grids: Result<crate::grid::GridScene, ToolError>,
    /// The body facts of a received IFC file (`None`: nothing new — a store refresh, or the
    /// same source snapshot again). `Err`: the facts could not be read; the window keeps its
    /// picture and says why.
    pub foreign: Option<Result<BTreeMap<ElementId, ForeignBody>, String>>,
    /// The model processes this refresh started and its wall time on the worker.
    pub timing: RefreshTiming,
}

/// Reads the model, its guides and its catalogue from the same worker inspection.
pub fn refresh_store(
    store: &Path,
    known: &Known,
    overlay: Option<&crate::colour_sets::Overlay>,
) -> Reloaded {
    refresh(store, known, overlay, None)
}

/// Refreshes one verified head through a supplied model worker.
pub fn refresh_store_at(
    executable: &Path,
    store: &Path,
    known: &Known,
    overlay: Option<&crate::colour_sets::Overlay>,
) -> Reloaded {
    refresh(store, known, overlay, Some(executable))
}

fn refresh(
    store: &Path,
    known: &Known,
    overlay: Option<&crate::colour_sets::Overlay>,
    executable: Option<&Path>,
) -> Reloaded {
    let started = Instant::now();
    let worker = || {
        let executable =
            executable.map_or_else(worker_executable, |path| Ok(path.to_path_buf()))?;
        let control = view_control()?;
        Ok::<_, Error>((executable, control))
    };
    let (scene, definitions, grids) = match worker() {
        Ok((executable, control)) => match beamcraft_commands::worker::refresh_store_at(
            &executable,
            &store.to_string_lossy(),
            &control,
        ) {
            Ok(Some(refresh)) => {
                let grids = refresh
                    .guides
                    .map_err(ToolError::from)
                    .and_then(crate::grid::GridScene::from_guides);
                let overlay = crate::colour_sets::Overlay::with_faults(
                    overlay,
                    grids.iter().flat_map(|g| g.bolt_faults.keys().copied()),
                );
                (
                    refresh
                        .snapshot
                        .map_err(worker_error)
                        .and_then(|snapshot| reload_parts(snapshot, known, overlay.as_deref())),
                    refresh
                        .catalog
                        .map(Definitions::from_catalog)
                        .map_err(ToolError::from),
                    grids,
                )
            }
            Ok(None) => (
                Err(Error::NoRevision),
                Err(ToolError::local(
                    "NOT_FOUND",
                    "the store has no revision yet",
                )),
                Ok(crate::grid::GridScene::default()),
            ),
            Err(failure) => {
                let definitions = ToolError::local(failure.code.as_str(), failure.message.clone());
                (
                    Err(worker_error(failure)),
                    Err(definitions),
                    Ok(crate::grid::GridScene::default()),
                )
            }
        },
        Err(error) => {
            let definitions = ToolError::local("BACKEND_UNAVAILABLE", error.to_string());
            (
                Err(error),
                Err(definitions),
                Ok(crate::grid::GridScene::default()),
            )
        }
    };
    Reloaded {
        scene,
        definitions,
        grids,
        foreign: None,
        timing: RefreshTiming {
            processes: 1,
            total_ms: started.elapsed().as_secs_f64() * 1000.0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_refresh_reads_one_pinned_revision_and_recognises_an_unchanged_view() {
        use beamcraft_commands::project::{ProjectContext, create_project};
        use beamcraft_host::revision::NoFault;
        use beamcraft_model::id::{OpId, ProjectId, RevisionId, Uuid7, WorkspaceId};

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("bc-native-refresh-{}-{now}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let empty = refresh_store(&root, &Known::default(), None);
        assert!(matches!(empty.scene, Err(Error::NoRevision)));
        assert_eq!(empty.definitions.unwrap_err().code, "NOT_FOUND");

        steel::layer::install();
        let uuid = Uuid7::parse("019a7bf0-0000-7000-8000-00000000a001").unwrap();
        let context = ProjectContext {
            op_id: OpId::from_uuid(uuid),
            revision_id: RevisionId::from_uuid(uuid),
            actor: uuid,
            project: ProjectId::from_uuid(uuid),
            workspace: WorkspaceId::from_uuid(uuid),
        };
        let project = create_project(&root, "Model", None, &context, &mut NoFault).unwrap();
        let first = refresh_store(&project.path, &Known::default(), None);
        let Refreshed::New(scene) = first.scene.unwrap() else {
            panic!("an opened project supplies a new viewport snapshot");
        };
        let head = first.definitions.unwrap().head.unwrap();
        assert_eq!(head.revision_id, context.revision_id.to_string());
        assert_eq!(scene.0.pin().revision().to_string(), head.manifest_digest);
        assert_eq!(first.timing.processes, 1);
        assert!(first.grids.unwrap().lines.is_empty());

        let known = Known {
            token: Some(scene.0.token().clone()),
            resident: BTreeSet::new(),
        };
        let again = refresh_store(&project.path, &known, None);
        assert!(matches!(again.scene, Ok(Refreshed::Unchanged)));
        assert_eq!(again.definitions.unwrap().head, Some(head));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_default_base_needs_a_home() {
        assert_eq!(default_base(|_| None), None);
    }

    #[test]
    fn the_default_base_resolves_from_the_environment_map() {
        let home = PathBuf::from("/users/dev");
        let env = |key: &str| match key {
            "HOME" | "USERPROFILE" => Some(home.clone()),
            _ => None,
        };
        let base = default_base(env).expect("the platform variable is set");
        if cfg!(target_os = "macos") {
            assert_eq!(base, home.join("Library/Application Support"));
        } else if cfg!(windows) {
            assert_eq!(base, home);
        } else {
            assert_eq!(base, home.join(".local/share"));
        }
    }

    #[test]
    fn a_relative_xdg_data_home_is_treated_as_unset() {
        if cfg!(target_os = "macos") || cfg!(windows) {
            return;
        }
        let env = |key: &str| match key {
            "XDG_DATA_HOME" => Some(PathBuf::from("relative/path")),
            "HOME" => Some(PathBuf::from("/home/u")),
            _ => None,
        };
        assert_eq!(
            default_base(env),
            Some(PathBuf::from("/home/u/.local/share"))
        );
    }

    #[test]
    fn a_refresh_builds_nothing_for_the_snapshot_on_screen_and_reuses_resident_meshes() {
        use beamcraft_engine::ViewPin;
        use beamcraft_engine::synthetic::plate_scene;
        use beamcraft_model::digest::Sha256;
        let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
        let snapshot =
            ViewSnapshot::build(pin, plate_scene(6, false).unwrap(), &Limits::default()).unwrap();
        // Nothing on screen yet: a new scene with every mesh expanded.
        let Ok(Refreshed::New(first)) = reload_parts(snapshot.clone(), &Known::default(), None)
        else {
            panic!("a first refresh builds the scene");
        };
        assert!(
            first
                .1
                .meshes
                .iter()
                .all(|m| !m.resident && !m.vertices.is_empty())
        );
        // The same snapshot again: nothing to build or upload.
        let known = Known {
            token: Some(snapshot.token().clone()),
            resident: first.1.meshes.iter().map(|m| m.digest).collect(),
        };
        assert!(matches!(
            reload_parts(snapshot.clone(), &known, None),
            Ok(Refreshed::Unchanged)
        ));
        // Another snapshot whose meshes the device holds: built, but nothing expanded again.
        let known = Known {
            token: None,
            ..known
        };
        let Ok(Refreshed::New(again)) = reload_parts(snapshot.clone(), &known, None) else {
            panic!("another token builds the scene");
        };
        assert!(
            again
                .1
                .meshes
                .iter()
                .all(|m| m.resident && m.vertices.is_empty())
        );
    }

    #[test]
    fn a_file_store_root_is_refused_and_a_directory_or_a_missing_path_is_not() {
        // Issue 616: the refusal names the caller's fix, the CLI's message word for word.
        let base = std::env::temp_dir().join(format!("beamcraft-root-{}", std::process::id()));
        let file = base.join("joint.ifc");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(&file, b"ISO-10303-21;").unwrap();
        let Error::Rejected(rejection) = file_store_root(&file).unwrap() else {
            panic!("a regular file store root is a refusal");
        };
        assert_eq!(rejection.code, "INVALID_ARGUMENT");
        assert_eq!(
            rejection.message,
            "the store root is a file and not a store; render an IFC file with --source FILE"
        );
        // A directory is a store root as far as this gate sees; so is a path that is not
        // there yet, where the store reader reports the problem.
        assert!(file_store_root(&base).is_none());
        assert!(file_store_root(&base.join("absent")).is_none());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
