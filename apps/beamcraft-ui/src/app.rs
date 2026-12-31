// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The eframe window: a side panel with the revision, counts, units and adapter, and the viewport
//! navigated through one of two input presets: `Mouse` (wheel-button drag pans,
//! Ctrl + wheel-button drag orbits, the left button stays free for selection) or `Trackpad`
//! (primary drag orbits, Shift + primary drag pans, pinch zooms); the start preset follows the
//! platform (`Trackpad` on macOS, `Mouse` elsewhere). In both the wheel zooms toward
//! the cursor, F fits and R reloads.

pub mod annotation_panel;
mod array_panel;
mod assembly_panel;
mod axes_mark;
mod bolt_catalog;
mod bolt_panel;
mod contour_grips;
mod creation_panel;
mod end_plates;
mod export_panel;
mod fit_panel;
mod grid_panel;
mod level_panel;
mod member_grips;
mod numbering_panel;
mod part_properties;
mod pass_panel;
mod pick_cycle;
mod point_selection;
mod profile_catalog;
mod reference_panel;
mod review_panel;
mod switches;
mod turn_panel;
mod view_panel;
mod weld_panel;
mod work_area;
mod workbench;

enum PropertyOutcome {
    Note(String),
    SelectionMoved(String),
    Corners {
        base: String,
        revision: RevisionStamp,
        count: usize,
    },
}

use crate::camera::{Camera, View};
use crate::command::Selected;
use crate::dialog::{FileChoice, Picker};
use crate::edit::{EditKind, Edited, Editor, Epoch, Target, ground_point, ray_through};
use crate::perf::{Observed, PerfRun, Phase as PerfPhase, RefreshTiming, Request};
use crate::props::{Properties, RevisionStamp, State};
use crate::publish::{Phase, Published, Publisher, Status};
use crate::render::{Renderer, Uploaded};
use crate::scene::{GhostMesh, SceneSummary};
use crate::source::{Known, Refreshed, Reloaded};
use crate::stats::Stats;
use crate::tools::{BeamPlace, Choice, Created, MAX_TEXT, ToolError, ToolKind, Tools};
use crate::{Error, check_font, command, json_string, source};
use beamcraft_engine::ViewSnapshot;
use beamcraft_engine::element::ElementId;
use beamcraft_host::control::Cancellation;
use beamcraft_model::command::Placement;
use session::settings::{self, CameraPreference, Settings};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};
use steel::engine::member::{AuthoredMember, ProfileInfo};
use steel::model::command::MemberKind as ModelMemberKind;

/// Where a `--perf-run` report goes: the JSON object and whether every phase succeeded.
pub type PerfReport = Sender<(String, bool)>;

/// Where the window reads its model from.
#[derive(Debug, Clone)]
pub struct Source {
    /// The published store. Unused while [`Source::ifc_source`] is set: a received IFC file
    /// is not a store, and the read-only gates keep every store query away from this path.
    pub store: PathBuf,
    /// The received IFC file the window shows instead of a store (`--source`): one read-only
    /// display bundle, nothing written anywhere (issue 614).
    pub ifc_source: Option<PathBuf>,
    /// The personal workspace directory when the window was opened on one (`--workspace`): it is
    /// then also `store`, and undo and redo act on it.
    pub workspace: Option<PathBuf>,
    /// The published store the workspace was forked from (`--published`), the target of Publish.
    pub published: Option<PathBuf>,
    /// The viewport's MSAA sample count, 1 or 4; `None` is the adapter's default
    /// ([`crate::render::samples_for`]).
    pub samples: Option<u32>,
    /// The author identity recorded with edits. The worker supplies one when omitted.
    pub actor: Option<String>,
    /// The environment chosen at start, shown in the header.
    pub environment: Option<String>,
    /// The author's name, shown in the header.
    pub author: Option<String>,
    /// The user's configuration directory (`--config-dir`); `None` is the platform default. The
    /// render-mode shortcuts are read from it, and the side-panel camera choice is read from
    /// and saved to its settings file.
    pub config_dir: Option<PathBuf>,
}

impl Source {
    /// True when this window shows a received IFC file instead of a store: it writes nothing
    /// and reads no store, so every editing command and store query stays off (issue 614).
    pub fn read_only(&self) -> bool {
        self.ifc_source.is_some()
    }
}

/// The scene on screen: the pinned snapshot, its buffers on the device and what the window
/// needs of the rest (origin, framing, counts). The expanded display buffers are not kept once
/// they are on the device (issue 26, finding 3).
struct Loaded {
    /// Shared with the selection worker, which picks on what the window shows.
    snapshot: Arc<ViewSnapshot>,
    /// What the drawn scene (the active pane's hidden kinds applied) reports: counts and the
    /// bounds the device buffers are relative to.
    summary: SceneSummary,
    /// What the whole delivered snapshot reports: the framing of the model. Display filters
    /// (`recolour`) never touch it, so hiding a category does not pull the camera onto the
    /// rest (issue 562 item 19).
    full: SceneSummary,
    uploaded: Uploaded,
}

/// Revisions made by one many-part Detailing batch: undone, then redone, as one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HistoryGroup {
    /// How many revisions the batch made.
    pub(crate) count: usize,
    /// Whether the next step of the group is an undo (else a redo).
    pub(crate) undo: bool,
    /// The reload count at which the group is still the latest change.
    pub(crate) at: u64,
}

/// A copy or move by two points in progress (Ctrl+C / Ctrl+M).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TwoPoint {
    /// `Copy` or `Move`.
    pub(crate) kind: EditKind,
    /// The origin point, once picked.
    pub(crate) from: Option<[f64; 3]>,
    endpoint: Option<(String, crate::edit::AxisEnd)>,
    points: Option<point_selection::SelectedPoints>,
    /// What the points define: a displacement, or a rotation or mirror of the bench.
    turn: turn_panel::Mode,
}

#[derive(Clone, Copy)]
enum Browse {
    OpenIfc,
    Reference,
    ExportViewPresets,
    ImportViewPresets,
}

/// The window state.
pub struct App {
    pub(crate) appearance: Option<crate::appearance::Appearance>,
    pub(crate) from_library: bool,
    pub(crate) return_to_library: bool,
    state: eframe::egui_wgpu::RenderState,
    source: Source,
    /// The counters of the work this window does, shared with its worker threads (see
    /// [`crate::stats`]). One per window, so tests never count into each other.
    stats: Arc<Stats>,
    loaded: Option<Loaded>,
    error: Option<String>,
    text: bool,
    adapter: String,
    last: Instant,
    fps: f32,
    tools: Tools,
    job: Option<Receiver<Result<Created, ToolError>>>,
    reload_job: Option<Receiver<Reloaded>>,
    reload_queued: bool,
    /// The store watcher: one message per head change another process committed, so the view
    /// refreshes without the `R` key. `None` when the watcher thread could not start. A
    /// source file instead watches the file itself (see [`App::spawn_file_watch`]).
    store_watch: Option<Receiver<()>>,
    /// The watcher's shutdown handle: dropping it (with the window) ends the thread even
    /// when the store never changes again. Never read: its drop is the shutdown.
    #[expect(dead_code)]
    store_watch_shutdown: Option<Sender<()>>,
    /// The IFC body facts of the loaded source snapshot (`ifc-shapes`), keyed by the display
    /// id each body became; empty while no facts are loaded. Shared with the pick worker, so
    /// a click can name the body it hit without a store (issue 614).
    foreign: Arc<BTreeMap<ElementId, crate::source::ForeignBody>>,
    /// Why the body facts of a source file are missing, when a refresh could not read them.
    foreign_note: Option<String>,
    /// What the panel drawn last found wrong, for the status bar: no panel shows it itself.
    panel_problem: Option<String>,
    /// The result of the last Preview, Cancel or Commit.
    tool_note: Option<Result<String, String>>,
    /// The two-click 3D placement of the member tool (issue #134).
    beam: BeamPlace,
    /// Whether viewport clicks place the beam instead of selecting.
    beam_mode: bool,
    plate_mode: bool,
    plate_draft: crate::creation::ContourDraft,
    plate_hover: Option<[f64; 3]>,
    snap_hover: Option<beamcraft_engine::query::pick::SnapKind>,
    /// Where the pointer resolves while placing a beam or column, snapped when a snap applies.
    member_cursor: Option<[f64; 3]>,
    distance_input: String,
    distance_aim: Option<[f64; 3]>,
    /// Temporary Tekla-style Ctrl+Click reference origin for relative offset placement.
    pub(crate) ctrl_reference: Option<[f64; 3]>,
    /// Which of the snap candidates under the cursor applies: Tab steps to the next one, a
    /// pointer move returns to the first (the strongest).
    pub(crate) snap_cycle: usize,
    /// Tab over a resting pointer on the Select bench: what a click takes (Apibim-com/BeamCraft#851).
    pick_cycle: Option<pick_cycle::PickCycle>,
    /// The part Tab offered, while the armed tool handles the click that took it.
    tool_offer: Option<beamcraft_engine::ElementId>,
    /// A part id the next selection reads instead of picking (from the Tab cycle or a mark).
    forced_pick: Option<String>,
    /// The selected cut or hole record: part, record family, ordinal.
    picked_record: Option<(
        beamcraft_engine::ElementId,
        beamcraft_engine::views::RecordKind,
        u16,
    )>,
    /// The record panel's fields.
    record_form: pick_cycle::RecordForm,
    /// Cut and hole marks of the snapshot on screen.
    record_marks: pick_cycle::RecordMarks,
    /// The drag of the selected plane cut's arrow grip.
    cut_drag: Option<pick_cycle::CutDrag>,
    /// Whether the views show the cut marks and offer records to Tab (a view setting).
    pub(crate) show_cuts: bool,
    plate_input: [String; 2],
    plane_form: crate::work_plane::Form,
    plane_pick: bool,
    /// The millimetre-quantized hover end the current ghost was built for: the buffers rebuild
    /// only when the preview actually moves.
    ghost_end: Option<[i64; 3]>,
    /// The member form the current ghost was built from: a new position, roll or profile
    /// rebuilds it although the end did not move.
    ghost_form: Option<crate::tools::MemberForm>,
    beam_hover: Option<[f64; 3]>,
    /// Why the last definitions refresh failed; kept apart from `tool_note` so neither hides the other.
    refresh_error: Option<String>,
    editor: Editor,
    edit_job: Option<EditJob>,
    /// Model reloads started so far; a history group is valid only while nothing else
    /// reloaded the model after it.
    reloads: u64,
    /// The revisions of the last many-part Detailing batch, undone and redone as one step.
    history_group: Option<HistoryGroup>,
    select_job: Option<SelectJob>,
    select_epoch: Epoch,
    /// The result of the last select, edit, undo or redo.
    edit_note: Option<Result<String, String>>,
    /// Flips the scroll zoom direction (macOS natural scrolling inverts it); pinch and keys keep theirs.
    invert_zoom: bool,
    /// F8: the views do not rotate (Tekla's rotation lock); pan and zoom still work.
    pub(crate) rotation_locked: bool,
    /// Ctrl+C / Ctrl+M armed: the next clicks pick the origin and the destination point.
    pub(crate) two_point: Option<TwoPoint>,
    /// Where an area-selection drag started.
    area_start: Option<egui::Pos2>,
    point_selection: point_selection::State,
    /// The elements a multi-selection took; the primary one is `editor.selected`.
    selected_many: Vec<String>,
    /// The head the shown properties were last read again for, so a reading that stays behind is
    /// asked for once.
    stale_head: Option<crate::props::RevisionStamp>,
    pending_selection_clicks: std::collections::VecDeque<crate::edit::Ray>,
    part_properties: Option<part_properties::Read>,
    /// The outline of the area selection, keyed by its ids and the snapshot token.
    many_edges: (String, Vec<[[f64; 3]; 2]>),
    /// The active viewport input binding preset. A window starts on the side-panel choice
    /// saved in the settings file, or on the platform default when nothing is saved
    /// (`Trackpad` on macOS, `Mouse` elsewhere); a click in the side panel saves the choice.
    preset: Preset,
    props: Properties,
    props_job: Option<Receiver<Result<PropertyOutcome, ToolError>>>,
    /// The result of the last property Preview, Cancel or Commit.
    props_note: Option<Result<String, String>>,
    /// The D05 sheet editor: hand placement of a drawing document's views.
    sheet_editor: crate::sheet::SheetEditor,
    /// The D03 drawing document window: freshness, publication and version-bound export.
    drawing_manager: crate::drawing::Manager,
    publisher: Publisher,
    publish_job: Option<Receiver<Result<Published, ToolError>>>,
    status_job: Option<Receiver<Result<Status, ToolError>>>,
    status_queued: bool,
    /// The `--perf-run` driver and where its report goes, when one runs.
    perf: Option<(PerfRun, PerfReport)>,
    /// Refresh results consumed, whatever their outcome (read by the perf driver).
    reloads_finished: u64,
    /// Commit results consumed, and whether the last one succeeded (read by the perf driver).
    commits_finished: u64,
    last_commit_ok: bool,
    /// Selection results consumed, a stale one too (read by the perf driver).
    selects_finished: u64,
    /// Worker timings of the refreshes consumed while a perf run is active.
    refresh_timings: Vec<RefreshTiming>,
    /// The tool chosen on the ribbon; the inspector shows what it needs.
    bench: workbench::Bench,
    /// The command category shown on the ribbon.
    ribbon_tab: workbench::RibbonTab,
    /// Whether the workspace panel is expanded along the left side of the window.
    menu_open: bool,
    grid_form: crate::grid::GridForm,
    grid_line: crate::grid::DrawLineForm,
    grid_drawn: bool,
    grid_scene: crate::grid::GridScene,
    grid_job: Option<Receiver<Result<crate::grid::CreatedGrid, ToolError>>>,
    level_panel: level_panel::LevelPanel,
    grid_note: Option<Result<String, String>>,
    grid_edit: Option<grid_panel::GridEdit>,
    grid_refresh_edit: bool,
    /// Frame the view once the running grid command lands: a first grid in an empty model.
    grid_fit_after: bool,
    /// D06 annotations: placement tool, listed rows and their jobs.
    annotation: annotation_panel::Panel,
    /// The V10 Weld bench: the picked pair, the form and its commit job.
    weld: weld_panel::Panel,
    /// The Fit end, Cut and Hole benches: picked parts/points and running commit job.
    fit: fit_panel::Panel,
    /// The A10 directional pass bench: the picked bent plate, the form and its commit job.
    pass: pass_panel::Panel,
    /// The V19 Bolt bench: the picked parts and points, the form and its jobs.
    bolt_catalog: bolt_catalog::State,
    bolt: bolt_panel::Panel,
    /// The Assemblies bench (#844).
    assembly: assembly_panel::Panel,
    /// The Numbering bench (#846).
    numbering: numbering_panel::Panel,
    /// The USD Reference Models bench (#850).
    reference: reference_panel::Panel,
    /// The Linear and Polar Array bench (#845).
    array: array_panel::Panel,
    turn: turn_panel::Panel,
    /// Interactive Profile Catalogue and parametric section creator (#840).
    pub(crate) profile_catalog: profile_catalog::State,
    /// The bottom bar's selection switches and snap panel (V11): picking-only state.
    selection: crate::selection::Selection,
    /// The selected plate's contour grips (V18): the drag in progress and the commit in flight.
    contour: contour_grips::Grips,
    member_grips: member_grips::Grips,
    /// The page the application menu shows.
    menu_section: workbench::MenuSection,
    /// What the last menu action reported, shown under the page heading.
    pub(crate) menu_note: Option<Result<String, String>>,
    /// The menu's New page: the new-model form, kept while the window lives so a typed name
    /// survives leaving the page.
    menu_new: crate::library::NewModelForm,
    /// The menu's Open page: the recent models and "Browse…".
    menu_models: crate::library::ModelPicker,
    /// The menu's Export page: the IFC form, kept while the window lives so a typed path
    /// survives leaving the page.
    menu_export: export_panel::Form,
    picker: Picker<Browse>,
    /// A model the window should switch to, set by the menu's New and Open; Shell reads it
    /// after the frame.
    pub(crate) open_request: Option<PathBuf>,
    /// A received IFC file the window should switch to (the export panel's «Open IFC…»),
    /// read-only; read before [`App::open_request`], so a plain path never wins over a file.
    pub(crate) open_source_request: Option<PathBuf>,
    /// The read of the menu's Project page, running on a worker thread.
    project_job: Option<Receiver<Result<crate::library::ProjectFacts, String>>>,
    /// What the Project page shows: the project read from the store's head, or why it could not
    /// be read; `None` while the read runs or before the page was opened.
    project_facts: Option<Result<crate::library::ProjectFacts, String>>,
    components: Option<end_plates::Catalog>,
    command_search: bool,
    command_focus: bool,
    command_query: String,
    /// Whether the Details window is open.
    details: bool,
    /// A fit requested by the ribbon or command search, applied in the next frame.
    pending_fit: bool,
    /// The next refresh keeps the camera: a window-run undo or redo is view state, not model
    /// state, so the delivery tracks the framing without fitting (issue 562 item 50).
    keep_camera: bool,
    logo: Option<egui::TextureHandle>,
    logo_tried: bool,
    /// The render-mode shortcuts: the user's file or the defaults.
    shortcuts: crate::shortcuts::Shortcuts,
    /// Why the shortcuts file was not used, when it was not.
    shortcuts_note: Option<String>,
    /// Actual world boundary segments, cached by selected identity and snapshot token.
    selection_edges: ((String, String), Vec<[[f64; 3]; 2]>),
    /// The uncommitted cut-plane form (V15); applying it fills `cut`.
    cut_form: crate::cut_plane::Form,
    /// The window's applied display cut; `None` shows the whole model.
    cut: Option<beamcraft_engine::view_clipping::Clipping>,
    /// The last cut outcome or refusal; it stays until the next one, so a refusal is readable
    /// (issue 569 item 21: the message of one frame is no message).
    cut_note: Option<Result<String, String>>,
    /// The model views of this model (V12): the book, the browser and properties state and the
    /// panes of the work area (the last one is active).
    views: crate::views::Views,
    /// The work plane the free 3D view had before a view installed its own.
    views_input: Option<Option<beamcraft_engine::work_plane::WorkPlane>>,
    /// The saved representation sets of the user (V17): the class preset plus
    /// `colour-sets.json`.
    colour_sets: crate::colour_sets::Sets,
    /// Why the colour-sets file was not used, when it was not.
    colour_sets_note: Option<String>,
    /// The set the colour combo shows; applying it evaluates it and fills `colour`.
    colour_pick: String,
    /// The applied colour overlay and the set it was built from; `None` colours nothing (V17).
    colour: Option<(String, Arc<crate::colour_sets::Overlay>)>,
    /// A set evaluation in flight.
    colour_job: Option<ColourJob>,
    /// The last colour outcome, shown in the colour panel.
    colour_note: Option<Result<String, String>>,
    /// Whether colour state was chosen in this window: a Show, a Hide or the applied default.
    /// The catalogue default (issue 526) rides the first delivered scene only while the user
    /// keeps no colour set of their own, and never returns once they chose.
    colour_touched: bool,
    /// The overlay the running refresh builds its scene with (V17): if the user changes or
    /// clears the set while the refresh runs, the delivered scene is recoloured once, so stale
    /// colours can never return or outlive their set.
    reload_overlay: Option<Arc<crate::colour_sets::Overlay>>,
}

/// Records a scene swap in the perf counters: the CPU display bytes and the snapshot mesh bytes
/// the window keeps from now on.
fn note_loaded(stats: &Stats, loaded: &Loaded) {
    stats.reloads_applied.add(1);
    // `Loaded` keeps no display buffer.
    stats.retained_display_bytes.set(0);
    stats.snapshot_mesh_bytes.set(
        loaded
            .snapshot
            .meshes()
            .iter()
            .map(|m| m.bytes().len() as u64)
            .fold(0, u64::saturating_add),
    );
}

/// A lookup in flight: the epoch it was asked under, its receiver and the flag that gives it up.
struct SelectJob {
    asked: u64,
    rx: Receiver<Result<Option<Selected>, ToolError>>,
    cancel: Cancellation,
    /// The window re-reads the selection after an edit: the user asked for nothing, so its
    /// answer keeps the edit's outcome in the status line and shows no "Looking up…".
    refresh: bool,
    toggle: bool,
    /// Properties typed and not applied yet stay in the form: the window reads a moved model again
    /// by itself.
    keep_edits: bool,
}

struct EditJob {
    rx: Receiver<Result<Edited, ToolError>>,
    may_commit_partially: bool,
}

/// A set evaluation in flight (V17): the set it colours, its receiver and the flag that gives
/// it up when the overlay is cleared while the queries still run. `auto` marks the default
/// catalogue evaluation the window started on its own (issue 526): read-only queries that
/// must not hold the one-command-at-a-time lane the user-invoked runs share.
struct ColourJob {
    set: String,
    rx: Receiver<Result<crate::colour_sets::Overlay, String>>,
    cancel: Cancellation,
    auto: bool,
}

/// The viewport input binding preset. `Mouse` keeps the left button free for selection: the
/// camera moves with the wheel button only. `Trackpad` is the laptop mapping for users without
/// a wheel: primary drag orbits, Shift + primary drag or secondary drag pans, pinch zooms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Preset {
    /// Mouse bindings: wheel zooms toward the cursor, wheel-button drag pans,
    /// Ctrl + wheel-button drag orbits, and the left button never moves the camera.
    Mouse,
    /// Trackpad (macOS) bindings: the start preset on macOS, selectable in the side panel
    /// everywhere.
    Trackpad,
}

impl Default for Preset {
    /// The bindings a fresh viewport starts on. A macOS laptop usually has no wheel button,
    /// so macOS starts on the trackpad mapping; every other platform starts on the mouse
    /// mapping. An explicit side-panel choice keeps winning over this start value: it is
    /// saved in the settings file and read back at the next start.
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            Self::Trackpad
        } else {
            Self::Mouse
        }
    }
}

impl Preset {
    fn orbit_drag(
        self,
        primary: bool,
        secondary: bool,
        middle: bool,
        ctrl: bool,
        shift: bool,
    ) -> bool {
        match self {
            Self::Mouse => middle && ctrl,
            Self::Trackpad => primary && !shift && !secondary,
        }
    }

    /// The stored spelling of this preset in the settings file.
    const fn stored(self) -> CameraPreference {
        match self {
            Self::Mouse => CameraPreference::Mouse,
            Self::Trackpad => CameraPreference::Trackpad,
        }
    }

    /// The preset a window starts on: the choice saved in the settings file, else the
    /// platform default.
    fn from_stored(choice: Option<CameraPreference>) -> Self {
        choice.map_or_else(Self::default, |choice| match choice {
            CameraPreference::Mouse => Self::Mouse,
            CameraPreference::Trackpad => Self::Trackpad,
        })
    }
}

/// The camera preset saved in the user's settings; `None` is nothing saved. A settings file
/// that cannot be read reads as nothing saved too: the viewport then follows the platform
/// default, and a damaged file is the start page's complaint, not this window's.
fn stored_camera(config_dir: Option<&Path>) -> Option<CameraPreference> {
    let dir = config_dir
        .map(Path::to_path_buf)
        .or_else(settings::default_dir)?;
    Settings::load(&dir).ok()?.camera
}

/// Saves `preset` as the user's side-panel choice, keeping every other stored setting.
fn remember_camera(config_dir: Option<&Path>, preset: Preset) -> Result<(), String> {
    let dir = config_dir
        .map(Path::to_path_buf)
        .or_else(settings::default_dir)
        .ok_or("no configuration directory is known")?;
    Settings::update(&dir, |settings| {
        settings.camera = Some(preset.stored());
        Ok(true)
    })
    .map(|_| ())
    .map_err(|e| format!("the camera preset could not be saved: {}", e.message))
}

/// One frame of viewport navigation in `Camera::navigate` argument space: orbit radians, a
/// screen-relative pan in millimetres and logarithmic zoom, mapped by the active `preset`.
/// `Mouse`: middle drag pans, Ctrl + middle drag orbits, a primary drag never moves the camera.
/// `Trackpad`: Shift + primary drag or secondary drag pans, primary drag orbits. The scroll
/// zoom sign follows `invert_zoom`; pinch zoom and the `+`/`-` keys keep their direction.
/// Scroll and pinch only count while the viewport is hovered. A hostile pinch factor is
/// dropped, not propagated, so what comes back is always finite and inside what `navigate`
/// accepts.
#[allow(clippy::too_many_arguments)] // one flat mapping from one frame of input to navigate's arguments
fn navigation(
    preset: Preset,
    pointer_delta: egui::Vec2,
    primary: bool,
    secondary: bool,
    middle: bool,
    ctrl: bool,
    shift: bool,
    distance: f32,
    viewport_height: f32,
    hovered: bool,
    scroll_y: f32,
    pinch: f32,
    zoom_in: bool,
    zoom_out: bool,
    invert_zoom: bool,
) -> ([f32; 2], [f32; 2], f32) {
    let sign = if invert_zoom { -1.0 } else { 1.0 };
    // The model follows the pointer exactly (issue 562 item 21): one point of drag covers the
    // screen millimetres one point spans at the target plane, not a fixed fraction of it.
    let factor = Camera::pan_per_pixel(distance, viewport_height);
    let pan = [-pointer_delta.x * factor, pointer_delta.y * factor];
    // Drag the visible model with the pointer; the orbit camera moves the other way.
    let orbit = [-pointer_delta.x * 0.008, pointer_delta.y * 0.008];
    let (orbit, pan) = if preset.orbit_drag(primary, secondary, middle, ctrl, shift) {
        (orbit, [0.0; 2])
    } else if match preset {
        Preset::Mouse => middle,
        Preset::Trackpad => (primary && shift) || secondary,
    } {
        ([0.0; 2], pan)
    } else {
        ([0.0; 2], [0.0; 2])
    };
    let scroll = if hovered {
        scroll_y * 0.002 * sign
    } else {
        0.0
    };
    // A pinch arrives as a multiplicative factor; the camera takes logarithmic zoom.
    let pinch = if hovered && pinch.is_finite() && pinch > 0.0 {
        pinch.ln()
    } else {
        0.0
    };
    const KEY_STEP: f32 = 0.25;
    let keys = KEY_STEP * (i32::from(zoom_in) - i32::from(zoom_out)) as f32;
    (orbit, pan, scroll + pinch + keys)
}

fn definition_label(label: &str) -> &str {
    label
        .rsplit_once(" (")
        .filter(|(_, tail)| {
            tail.trim_end_matches(')')
                .chars()
                .all(|c| c.is_ascii_hexdigit())
        })
        .map_or(label, |(name, _)| name)
}

fn unique_suffix<'a>(id: &'a str, others: &[&str]) -> &'a str {
    let mut length = id.len().min(8);
    loop {
        let suffix = id.get(id.len().saturating_sub(length)..).unwrap_or(id);
        if length >= id.len()
            || !others
                .iter()
                .any(|other| *other != id && other.ends_with(suffix))
        {
            return suffix;
        }
        length += 1;
    }
}

fn definition_choice_label(choice: &Choice, choices: &[Choice]) -> String {
    let label = definition_label(&choice.label);
    let duplicates = choices
        .iter()
        .filter(|c| definition_label(&c.label) == label)
        .map(|c| c.digest.as_str())
        .collect::<Vec<_>>();
    if duplicates.iter().any(|id| *id != choice.digest) {
        format!("{label} · {}", unique_suffix(&choice.digest, &duplicates))
    } else {
        label.to_owned()
    }
}

/// The level choices from the highest down, as the Levels panel lists them.
fn highest_first(levels: &[(String, String, f64)]) -> Vec<&(String, String, f64)> {
    let mut listed: Vec<_> = levels.iter().collect();
    listed.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    listed
}

fn level_choice_label(id: &str, levels: &[(String, String, f64)]) -> String {
    let Some((_, name, elevation)) = levels.iter().find(|(known, _, _)| known == id) else {
        return "Level unavailable".into();
    };
    let duplicates = levels
        .iter()
        .filter(|(_, n, e)| n == name && e == elevation)
        .map(|(known, _, _)| known.as_str())
        .collect::<Vec<_>>();
    let label = format!("{name} · {} mm", crate::edit::mm_text(*elevation));
    if duplicates.iter().any(|known| *known != id) {
        format!("{label} · {}", unique_suffix(id, &duplicates))
    } else {
        label
    }
}

/// A drop-down of store definitions; `required` removes the "none" entry.
fn choice_combo(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    current: &mut Option<String>,
    choices: &[Choice],
    required: bool,
) {
    let selected = current
        .as_ref()
        .map(|digest| {
            if digest == crate::props::MIXED_VALUE {
                return "Mixed".into();
            }
            choices.iter().find(|c| &c.digest == digest).map_or_else(
                || "Definition unavailable".to_owned(),
                |c| definition_choice_label(c, choices),
            )
        })
        .unwrap_or_else(|| if required { "choose…" } else { "none" }.to_owned());
    // The label sits in the properties grid's label column, as with the text fields.
    crate::kit::prop_row(ui, label, |ui| {
        egui::ComboBox::from_id_salt(id)
            .width(ui.available_width())
            .truncate()
            .selected_text(selected)
            .show_ui(ui, |ui| {
                if !required {
                    ui.selectable_value(current, None, "none");
                }
                for choice in choices {
                    ui.selectable_value(
                        current,
                        Some(choice.digest.clone()),
                        definition_choice_label(choice, choices),
                    );
                }
            });
    });
}

/// Shared profile picker row: dropdown + `…` button that opens the Profile Catalogue (#840).
pub(super) fn profile_row(
    ui: &mut egui::Ui,
    id: &str,
    current: &mut Option<String>,
    choices: &[Choice],
    required: bool,
) -> bool {
    let selected = current
        .as_ref()
        .map(|digest| {
            if digest == crate::props::MIXED_VALUE {
                return "Mixed".into();
            }
            choices.iter().find(|c| &c.digest == digest).map_or_else(
                || "Definition unavailable".to_owned(),
                |c| definition_choice_label(c, choices),
            )
        })
        .unwrap_or_else(|| if required { "choose…" } else { "none" }.to_owned());
    catalog_row(
        ui,
        "Profile",
        "Open Profile Catalogue (browse, preview & create profiles)",
        |ui, width| {
            egui::ComboBox::from_id_salt(id)
                .width(width)
                .truncate()
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    if !required {
                        ui.selectable_value(current, None, "none");
                    }
                    for choice in choices {
                        ui.selectable_value(
                            current,
                            Some(choice.digest.clone()),
                            definition_choice_label(choice, choices),
                        );
                    }
                });
        },
    )
}

/// Shared property picker with the same catalogue button and spacing for every definition.
fn catalog_row(
    ui: &mut egui::Ui,
    label: &str,
    tip: &str,
    picker: impl FnOnce(&mut egui::Ui, f32),
) -> bool {
    let mut open_catalog = false;
    crate::kit::prop_row(ui, label, |ui| {
        ui.horizontal(|ui| {
            let button_width = 26.0;
            let bounds = ui.available_width() - button_width - ui.spacing().item_spacing.x;
            picker(ui, bounds.max(0.0));
            if ui
                .add_sized(
                    [button_width, ui.spacing().interact_size.y],
                    egui::Button::new("…"),
                )
                .on_hover_text(tip)
                .clicked()
            {
                open_catalog = true;
            }
        });
    });
    open_catalog
}

fn point_fields(ui: &mut egui::Ui, point: &mut [String; 3]) {
    ui.horizontal(|ui| {
        // A share of the row, not a fixed width: three fixed 64 pt fields plus their labels
        // ran past the right edge of a narrow side panel and the Z field was clipped.
        let width = ((ui.available_width() - 72.0) / 3.0).max(40.0);
        for (axis, text) in ["X", "Y", "Z"].iter().zip(point.iter_mut()) {
            ui.label(*axis);
            ui.add(
                egui::TextEdit::singleline(text)
                    .desired_width(width)
                    .char_limit(MAX_TEXT),
            );
        }
    });
}

/// Draws the selected body's evaluated boundary instead of inventing corners from its bounds.
/// `clip` is the pane's display cut (V12 slab, V15 cut plane): an edge is drawn only where it
/// survives it, so a selected body hidden by the cut does not outline itself in empty space
/// (issue 569 item 2).
fn draw_selection(
    painter: &egui::Painter,
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
    edges: &[[[f64; 3]; 2]],
    clip: Option<&beamcraft_engine::view_clipping::Clipping>,
) {
    draw_outline(
        painter,
        rect,
        view,
        origin,
        edges,
        clip,
        crate::theme::BRAND,
    );
}

/// [`draw_selection`] in another colour, for a part that is only offered.
fn draw_outline(
    painter: &egui::Painter,
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
    edges: &[[[f64; 3]; 2]],
    clip: Option<&beamcraft_engine::view_clipping::Clipping>,
    colour: egui::Color32,
) {
    let project = |point: [f64; 3]| {
        let local = std::array::from_fn(|i| {
            (point.get(i).copied().unwrap_or(0.0) - origin.get(i).copied().unwrap_or(0.0)) as f32
        });
        let [x, y, z] = view.project(local);
        ((0.0..1.0).contains(&z) && x.is_finite() && y.is_finite()).then(|| {
            egui::pos2(
                rect.min.x + (x * 0.5 + 0.5) * rect.width(),
                rect.min.y + (0.5 - y * 0.5) * rect.height(),
            )
        })
    };
    let planes = clip
        .and_then(|clip| clip.effective().ok())
        .unwrap_or_default();
    // The point a share `t` toward `b`: one component per axis, no indexing.
    let toward = |a: [f64; 3], b: [f64; 3], t: f64| -> [f64; 3] {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]
    };
    let stroke = egui::Stroke::new(2.0, colour);
    'edge: for edge in edges {
        let (mut a, mut b) = (edge[0], edge[1]);
        for plane in &planes {
            let (da, db) = (plane.distance(a), plane.distance(b));
            if da < 0.0 && db < 0.0 {
                continue 'edge;
            }
            // Move the outside endpoint to the plane; the kept part is what a click could
            // still see.
            if da < 0.0 {
                a = toward(a, b, da / (da - db));
            } else if db < 0.0 {
                b = toward(b, a, db / (db - da));
            }
        }
        if let (Some(p), Some(q)) = (project(a), project(b)) {
            painter.line_segment([p, q], stroke);
        }
    }
}

/// Viewport clicks do not capture keyboard focus from construction input.
fn viewport_sense() -> egui::Sense {
    egui::Sense::CLICK | egui::Sense::DRAG
}

/// The Level value of a part with no level: short enough for the narrow value cell, where
/// "Not assigned" was cut to "Not assig…" (the 562 recheck).
const LEVEL_NONE: &str = "None";

/// The colour panel's note while a set picked in the list differs from the set shown: the
/// legend below still describes the shown one.
fn colour_pick_pending_text(shown: &str, pick: &str) -> String {
    format!("Showing {shown}. Show colours applies {pick}; the legend below is {shown}'s.")
}

/// The neutral properties note for a selected kind the editor has no editable properties for,
/// e.g. "Bolt group BG1: this kind has no editable properties here yet." An unnamed element
/// keeps the kind alone.
fn unsupported_kind_text(kind: &str, name: &str) -> String {
    let mut kind_title = String::new();
    let mut chars = kind.chars();
    if let Some(first) = chars.next() {
        kind_title.extend(first.to_uppercase());
        kind_title.push_str(chars.as_str());
    }
    if name.is_empty() {
        format!("{kind_title}: this kind has no editable properties here yet.")
    } else {
        format!("{kind_title} {name}: this kind has no editable properties here yet.")
    }
}

/// Rounds a raw engine quantity (the volume) to one decimal for display: the stored value
/// stays the engine's, only the panel's text is a display rounding. A raw float volume runs
/// wider than the value cell. The mass needs none: its `kg_display` is already the engine's
/// display value.
fn display_round(value: f64) -> String {
    format!("{:.1}", (value * 10.0).round() / 10.0)
}

/// A property field with the modelling tool's text limit.
/// The Apply and Reset buttons under the properties of a selection; says which was clicked.
fn apply_reset(ui: &mut egui::Ui, can_apply: bool, can_reset: bool) -> (bool, bool) {
    let mut clicked = [false; 2];
    ui.columns(2, |columns| {
        for ((column, clicked), (kind, label, enabled)) in
            columns.iter_mut().zip(&mut clicked).zip([
                (crate::theme::Kind::Primary, "Apply", can_apply),
                (crate::theme::Kind::Secondary, "Reset", can_reset),
            ])
        {
            *clicked = column
                .with_layout(
                    egui::Layout::top_down_justified(egui::Align::Center),
                    |ui| crate::theme::button(ui, kind, label, enabled).clicked(),
                )
                .inner;
        }
    });
    let [apply, reset] = clicked;
    (apply, reset)
}

fn field(ui: &mut egui::Ui, label: &str, text: &mut String) {
    crate::kit::prop_text_edit(
        ui,
        label,
        egui::TextEdit::singleline(text).char_limit(MAX_TEXT),
    );
}

/// Shared Class input + live USD/viewport class colour swatch (Tekla-style feedback).
pub(super) fn class_field(ui: &mut egui::Ui, text: &mut String) {
    class_field_with_hint(ui, text, "");
}

fn class_field_with_hint(ui: &mut egui::Ui, text: &mut String, hint: &str) {
    crate::kit::prop_row(ui, "Class", |ui| {
        let parsed = text.trim();
        let class = if parsed.is_empty() {
            Ok(0)
        } else {
            parsed.parse::<i32>()
        };
        let swatch = match class {
            Ok(c) => {
                let [r, g, b] = crate::colour_sets::class_rgb(c);
                Some((c, egui::Color32::from_rgb(r, g, b)))
            }
            Err(_) => None,
        };
        ui.horizontal(|ui| {
            let swatch_size = 16.0;
            let width = ui.available_width() - swatch_size - ui.spacing().item_spacing.x;
            ui.add(
                egui::TextEdit::singleline(text)
                    .desired_width(width.max(0.0))
                    .hint_text(hint)
                    .char_limit(MAX_TEXT),
            );
            let (rect, resp) =
                ui.allocate_exact_size(egui::Vec2::splat(swatch_size), egui::Sense::hover());
            if let Some((c, fill)) = swatch {
                let slot = u64::from(c.unsigned_abs()) % 8;
                ui.painter().rect_filled(rect, 3.0, fill);
                ui.painter().rect_stroke(
                    rect,
                    3.0,
                    egui::Stroke::new(1.0, crate::theme::Palette::current(ui).rule),
                    egui::StrokeKind::Inside,
                );
                resp.on_hover_text(format!("Class {c} · USD PartClass{slot}"));
            } else {
                ui.painter().rect_stroke(
                    rect,
                    3.0,
                    egui::Stroke::new(1.0, crate::theme::Palette::current(ui).error),
                    egui::StrokeKind::Inside,
                );
                resp.on_hover_text("Enter an integer class");
            }
        });
    });
}

/// Frames a pane's first scene. A default view saved with its own target opens on its own
/// camera (`own_camera`, see `default_view_camera`), as a double click opens any other view, so
/// its height, projection and orbit stay the saved ones (the 584 recheck on master: the fit
/// replaced a saved 10000 mm height, View properties then marked the fitted one changed, and
/// Apply wrote it back). A pane without a view, and the window's own "3D View", are fitted to
/// the scene.
fn first_framing(
    pane: &mut crate::panes::ViewPane,
    own_camera: Option<Result<Camera, crate::Error>>,
    target: [f32; 3],
    extent: f32,
    aspect: f32,
) -> Result<(), crate::Error> {
    match own_camera.filter(|_| pane.view.is_some()) {
        Some(camera) => {
            pane.camera = camera?;
            Ok(())
        }
        None => pane.camera.fit(target, extent, aspect),
    }
}

/// The offscreen render target size in device pixels: the viewport with its longest side clamped
/// to the renderer's 4096 limit, scaled as a whole. A target that keeps the viewport's aspect
/// ratio can be drawn over the whole panel without stretching the model (a wide window used to
/// widen the picture by the clamped-away part).
fn target_size(size: [f32; 2], scale: f32) -> [u32; 2] {
    let longest = size.iter().fold(0.0f32, |a, v| a.max(*v)) * scale;
    let factor = (4096.0 / longest).min(1.0);
    [
        ((size[0] * scale * factor) as u32).clamp(1, 4096),
        ((size[1] * scale * factor) as u32).clamp(1, 4096),
    ]
}

/// How often the window checks the store for revisions another process has committed.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);

/// The token of a store's committed revisions: one record file per committed write, so the
/// entry count and the newest file name together identify the head without trusting
/// filesystem timestamp resolution. A missing directory is "no signal yet", not an error:
/// the view-export reports the state of an empty store itself.
fn revisions_token(store: &Path) -> Option<(usize, String)> {
    let mut newest = String::new();
    let mut count = 0usize;
    for entry in std::fs::read_dir(store.join("revisions")).ok()? {
        let entry = entry.ok()?;
        count += 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name > newest {
            newest = name;
        }
    }
    Some((count, newest))
}

/// Watches a store and reports every change of its revisions as one message, so the window
/// refreshes by itself when another process (the CLI, an agent) commits to the store it
/// shows. Returns the signal receiver, the shutdown handle and the thread handle: the
/// watcher exits when the shutdown handle is dropped (the window's lifetime), whether or
/// not the store ever changes. `None` when the thread could not start: the `R` key keeps
/// working either way.
fn spawn_watch(store: PathBuf) -> Option<(Receiver<()>, Sender<()>, std::thread::JoinHandle<()>)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (shutdown_tx, shutdown_rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("beamcraft-watch".into())
        .spawn(move || {
            let mut seen = revisions_token(&store);
            loop {
                match shutdown_rx.recv_timeout(WATCH_INTERVAL) {
                    // The window dropped the handle (or asked to stop): exit without
                    // touching the filesystem again.
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
                let now = revisions_token(&store);
                if now != seen {
                    seen = now;
                    if tx.send(()).is_err() {
                        return; // the window is gone
                    }
                }
            }
        })
        .ok()?;
    Some((rx, shutdown_tx, spawned))
}

/// The token of a source file: its length and modification time. Timestamps alone do not
/// identify content, but the refresh re-reads the file's own digest, so a stale token only
/// costs one CLI read that finds the same bytes.
fn source_file_token(file: &Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Watches a received IFC file and reports every change as one message, so the window says
/// so and re-reads it instead of mixing heads (issue 614). The same shape as [`spawn_watch`].
fn spawn_file_watch(
    file: PathBuf,
) -> Option<(Receiver<()>, Sender<()>, std::thread::JoinHandle<()>)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (shutdown_tx, shutdown_rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("beamcraft-source-watch".into())
        .spawn(move || {
            let mut seen = source_file_token(&file);
            loop {
                match shutdown_rx.recv_timeout(WATCH_INTERVAL) {
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
                let now = source_file_token(&file);
                if now != seen {
                    seen = now;
                    if tx.send(()).is_err() {
                        return; // the window is gone
                    }
                }
            }
        })
        .ok()?;
    Some((rx, shutdown_tx, spawned))
}

/// One resolved world point, for notes and hints.
struct PointText([f64; 3]);
impl std::fmt::Display for PointText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [x, y, z] = self.0;
        // A residue that rounds to this decimal shows without its sign: `-0.0` reads as a
        // defect (issue 611), and a tenth of a millimetre carries no sign of its own.
        let axis = |v: f64| {
            let shown = format!("{v:.1}");
            if shown == "-0.0" {
                "0.0".to_owned()
            } else {
                shown
            }
        };
        write!(f, "({}, {}, {}) mm", axis(x), axis(y), axis(z))
    }
}

/// Inter from the admitted asset directory, validated before egui can panic on it.
pub(crate) fn inter(ctx: &egui::Context) -> bool {
    // CWD (an extracted package root), the source tree, then next to the executable: the
    // win/linux package puts assets beside it, the macOS .app bundle under its Resources
    // directory (Q02 packaging).
    let mut candidates = vec![
        Path::new("assets/fonts/inter/Inter-Regular.ttf").to_path_buf(),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/inter/Inter-Regular.ttf"),
    ];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("assets/fonts/inter/Inter-Regular.ttf"));
        candidates.push(dir.join("../Resources/assets/fonts/inter/Inter-Regular.ttf"));
    }
    let bytes = candidates.iter().find(|p| p.is_file()).map(|path| {
        use std::io::Read;
        let file = std::fs::File::open(path)?;
        let mut bytes = Vec::new();
        file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
            return Err(std::io::Error::other("Inter size limit"));
        }
        check_font(&bytes).map_err(std::io::Error::other)?;
        Ok(bytes)
    });
    let bold = crate::theme::bold_family();
    match bytes {
        Some(Ok(bytes)) => {
            let mut fonts = egui::FontDefinitions::empty();
            fonts
                .font_data
                .insert("Inter".into(), egui::FontData::from_owned(bytes).into());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.insert(family, vec!["Inter".into()]);
            }
            // Inter Bold beside the regular face, checked the same way; headings fall back to
            // the regular face without it.
            let mut bold_fonts = vec!["Inter".to_owned()];
            if let Some(bytes) = candidates
                .iter()
                .find(|p| p.is_file())
                .and_then(|regular| bounded_font(&regular.with_file_name("Inter-Bold.ttf")))
            {
                fonts.font_data.insert(
                    "Inter-Bold".into(),
                    egui::FontData::from_owned(bytes).into(),
                );
                bold_fonts.insert(0, "Inter-Bold".into());
            }
            fonts.families.insert(bold, bold_fonts);
            ctx.set_fonts(fonts);
            true
        }
        _ => {
            eprintln!("Inter is unavailable; the window runs without text.");
            let mut fonts = egui::FontDefinitions::empty();
            fonts.families.insert(bold, Vec::new());
            ctx.set_fonts(fonts);
            false
        }
    }
}

/// The bytes of a font file of at most 4 MiB that egui can load, or `None`.
fn bounded_font(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 || check_font(&bytes).is_err() {
        return None;
    }
    Some(bytes)
}

/// A contributor-original 32 x 32 window icon (an I-section silhouette), drawn in code. It
/// replaces eframe's built-in logo, which is not a BeamCraft mark.
pub fn icon() -> egui::IconData {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32u32 {
        for x in 0..32u32 {
            let flange = (4..10).contains(&y) || (22..28).contains(&y);
            let web = (13..19).contains(&x) && (10..22).contains(&y);
            let inside = (4..28).contains(&x) && (flange || web);
            rgba.extend_from_slice(if inside {
                &[46, 140, 209, 255]
            } else {
                &[0, 0, 0, 0]
            });
        }
    }
    egui::IconData {
        rgba,
        width: 32,
        height: 32,
    }
}

/// The window/application icon: the official logo on a rounded tile, the same picture as the
/// macOS ICNS, the Windows ICO and the Linux launcher icon (`assets/icons/beamcraft-icon.png`
/// next to the program or in the source tree; in the macOS bundle the grid-margin variant
/// `Contents/Resources/beamcraft-icon.png`, which eframe also applies to the Dock), averaged down to 256 x 256. When it
/// cannot be read, the coded [`icon`] is used, so no asset bytes are compiled into the binary.
pub fn load_icon() -> egui::IconData {
    const SIDE: u32 = 256;
    match crate::theme::app_icon_rgba(SIDE as usize) {
        Some(rgba) => egui::IconData {
            rgba,
            width: SIDE,
            height: SIDE,
        },
        None => icon(),
    }
}

impl App {
    /// Creates the window state and loads the accepted snapshot.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        source: Source,
        stats: Arc<Stats>,
    ) -> Result<Self, Error> {
        Self::with_perf_run(cc, source, None, stats)
    }

    /// [`App::new`] that also runs a `--perf-run` plan and sends its report (JSON, success).
    pub fn with_perf_run(
        cc: &eframe::CreationContext<'_>,
        source: Source,
        perf: Option<(Vec<PerfPhase>, PerfReport)>,
        stats: Arc<Stats>,
    ) -> Result<Self, Error> {
        let appearance = crate::appearance::Appearance::new(None);
        let mut app = Self::open(
            &cc.egui_ctx,
            cc.wgpu_render_state.as_ref(),
            source,
            perf,
            stats,
        )?;
        app.appearance = Some(appearance);
        Ok(app)
    }

    /// [`App::with_perf_run`] from a running window's context and render state, so a window that
    /// started on the start page can open a model later.
    pub fn open(
        ctx: &egui::Context,
        state: Option<&eframe::egui_wgpu::RenderState>,
        source: Source,
        perf: Option<(Vec<PerfPhase>, PerfReport)>,
        stats: Arc<Stats>,
    ) -> Result<Self, Error> {
        let state = state.cloned().ok_or(Error::Input("eframe requires wgpu"))?;
        let text = inter(ctx);
        crate::theme::install(ctx);
        let renderer = Renderer::with_samples(
            &state.adapter,
            &state.device,
            1280,
            800,
            source.samples,
            &stats,
        )?;
        let texture = state.renderer.write().register_native_texture(
            &state.device,
            &renderer.view,
            wgpu::FilterMode::Linear,
        );
        let info = state.adapter.get_info();
        let adapter = format!(
            "{} / {:?} / {:?}",
            info.name, info.device_type, info.backend
        );
        let publisher = Publisher::new(source.published.clone(), source.workspace.clone());
        let (shortcuts, shortcuts_note) =
            crate::shortcuts::Shortcuts::load(source.config_dir.as_deref());
        let (colour_sets, colour_sets_note) =
            crate::colour_sets::Sets::load(source.config_dir.as_deref());
        let colour_pick = colour_sets
            .list()
            .first()
            .map(|set| set.name.clone())
            .unwrap_or_default();
        // The side-panel camera choice comes back across restarts; nothing saved means the
        // platform default.
        let preset = Preset::from_stored(stored_camera(source.config_dir.as_deref()));
        let perf = perf.map(|(phases, report)| {
            let header = format!(
                "\"adapter\":{},\"device_type\":{},\"backend\":{},\"samples\":{},\"text\":{}",
                json_string(&info.name),
                json_string(&format!("{:?}", info.device_type)),
                json_string(&format!("{:?}", info.backend)),
                renderer.samples,
                text
            );
            (PerfRun::new(phases, header), report)
        });
        // A source file is watched for its own changes, a store for its revisions; both
        // deliver the same "refresh" message. `None` when the thread could not start: the
        // `R` key keeps working either way.
        let watched = if source.read_only() {
            let file = source
                .ifc_source
                .clone()
                .ok_or(Error::Input("a source window needs a file"))?;
            spawn_file_watch(file)
        } else {
            spawn_watch(source.store.clone())
        };
        let (store_watch, store_watch_shutdown) = match watched {
            Some((rx, shutdown, handle)) => {
                drop(handle);
                (Some(rx), Some(shutdown))
            }
            None => (None, None),
        };
        // The named-view sidecar is display state: a missing file is an empty book, and an
        // unreadable one only notes, never blocks opening the model. A source file keeps no
        // sidecar: its store path is a file, and nothing is written beside it (issue 614).
        let mut views = crate::views::Views::default();
        if !source.read_only() {
            match crate::views::load(&source.store) {
                Ok(book) => {
                    views.baseline = book.clone();
                    views.book = book;
                }
                Err(note) => views.note = Some(Err(note)),
            }
        }
        let (presets, presets_note) = crate::views::load_presets(source.config_dir.as_deref());
        views.presets = presets;
        if let Some(note) = presets_note {
            views.note = Some(Err(note));
        }
        // The main viewport is the first pane: the free 3D view, shaded, grid guides on, on the
        // target built above.
        views.pane_serial = views.pane_serial.saturating_add(1);
        let mut first = crate::panes::ViewPane::new(
            None,
            Camera::new([0.0; 3], 1000.0, 1.6)?,
            views.pane_serial,
        );
        first.target = crate::panes::RenderTarget::adopt(renderer, texture);
        views.panes.push(first);
        let mut app = Self {
            appearance: None,
            from_library: false,
            return_to_library: false,
            ribbon_tab: workbench::RibbonTab::Steel,
            menu_open: false,
            grid_form: crate::grid::GridForm::default(),
            grid_scene: crate::grid::GridScene::default(),
            grid_job: None,
            level_panel: level_panel::LevelPanel::default(),
            grid_note: None,
            grid_fit_after: false,
            annotation: annotation_panel::Panel::empty(),
            weld: weld_panel::Panel::default(),
            fit: fit_panel::Panel::empty(),
            pass: pass_panel::Panel::empty(),
            bolt_catalog: Default::default(),
            bolt: bolt_panel::Panel::empty(),
            assembly: assembly_panel::Panel::empty(),
            numbering: numbering_panel::Panel::empty(),
            reference: reference_panel::Panel::empty(),
            profile_catalog: profile_catalog::State::default(),
            array: array_panel::Panel::empty(),
            turn: turn_panel::Panel::default(),
            menu_section: workbench::MenuSection::default(),
            menu_note: None,
            menu_new: crate::library::NewModelForm::new(),
            menu_models: crate::library::ModelPicker::new(),
            picker: Picker::default(),
            menu_export: export_panel::Form::new(),
            open_request: None,
            open_source_request: None,
            project_job: None,
            project_facts: None,
            components: None,
            command_search: false,
            command_focus: false,
            command_query: String::new(),
            state,
            source,
            stats,
            loaded: None,
            error: None,
            text,
            adapter,
            last: Instant::now(),
            fps: 0.0,
            tools: Tools::default(),
            beam: BeamPlace::default(),
            beam_mode: false,
            plate_mode: false,
            plate_draft: crate::creation::ContourDraft::default(),
            plate_hover: None,
            snap_hover: None,
            member_cursor: None,
            distance_input: String::new(),
            distance_aim: None,
            ctrl_reference: None,
            snap_cycle: 0,
            pick_cycle: None,
            tool_offer: None,
            forced_pick: None,
            picked_record: None,
            record_form: Default::default(),
            record_marks: Default::default(),
            cut_drag: None,
            show_cuts: true,
            plate_input: ["0".into(), "0".into()],
            plane_form: crate::work_plane::Form::default(),
            plane_pick: false,
            ghost_end: None,
            ghost_form: None,
            beam_hover: None,
            job: None,
            reload_job: None,
            reload_queued: false,
            store_watch,
            store_watch_shutdown,
            foreign: Arc::new(BTreeMap::new()),
            foreign_note: None,
            panel_problem: None,
            tool_note: None,
            refresh_error: None,
            editor: Editor::default(),
            edit_job: None,
            reloads: 0,
            history_group: None,
            select_job: None,
            select_epoch: Epoch::default(),
            edit_note: None,
            invert_zoom: false,
            rotation_locked: false,
            two_point: None,
            area_start: None,
            point_selection: point_selection::State::default(),
            selected_many: Vec::new(),
            stale_head: None,
            pending_selection_clicks: Default::default(),
            part_properties: None,
            many_edges: Default::default(),
            preset,
            props: Properties::default(),
            sheet_editor: crate::sheet::SheetEditor::default(),
            drawing_manager: crate::drawing::Manager::default(),
            props_job: None,
            props_note: None,
            publisher,
            publish_job: None,
            status_job: None,
            status_queued: false,
            perf,
            reloads_finished: 0,
            commits_finished: 0,
            last_commit_ok: true,
            selects_finished: 0,
            refresh_timings: Vec::new(),
            bench: workbench::Bench::default(),
            grid_line: crate::grid::DrawLineForm::default(),
            grid_drawn: false,
            grid_edit: None,
            grid_refresh_edit: false,
            selection: crate::selection::Selection::default(),
            contour: contour_grips::Grips::default(),
            member_grips: member_grips::Grips::default(),
            details: false,
            pending_fit: false,
            keep_camera: false,
            logo: None,
            logo_tried: false,
            cut_form: crate::cut_plane::Form::default(),
            cut: None,
            cut_note: None,
            shortcuts,
            shortcuts_note,
            selection_edges: Default::default(),
            views,
            views_input: None,
            colour_sets,
            colour_sets_note,
            colour_pick,
            colour: None,
            colour_job: None,
            colour_note: None,
            colour_touched: false,
            reload_overlay: None,
        };
        app.tools.actor.clone_from(&app.source.actor);
        app.editor.actor.clone_from(&app.source.actor);
        app.props.actor.clone_from(&app.source.actor);
        app.ensure_default_view();
        app.adopt_default_view();
        app.reload();
        app.refresh_status();
        Ok(app)
    }

    /// Where the library picture of this model comes from when it is left: the model folder and
    /// the active view's image rect, in points. `None` for a received IFC file, which has no
    /// model folder to write into, and before the model has loaded.
    pub(crate) fn thumbnail_source(&self) -> Option<(PathBuf, egui::Rect)> {
        if self.source.read_only() || self.loaded.is_none() {
            return None;
        }
        let body = self.views.active_pane()?.body;
        (body.width() >= 8.0 && body.height() >= 8.0).then(|| (self.source.store.clone(), body))
    }

    /// Shows the views again in place of the menu page, so the picture taken when the model is
    /// left from the menu (back to the library, another model) is of the model, not the menu.
    pub(crate) fn show_views_for_thumbnail(&mut self) {
        self.menu_open = false;
    }

    /// The source of the model `open_request` asks for: this window's samples, author,
    /// environment and configuration, on a store opened from the library (no workspace, no
    /// publish target, as the start page opens one). Takes the request, except while a command
    /// of this window runs: the request then waits, so no command result is dropped with it.
    pub(crate) fn take_open_request(&mut self) -> Option<Source> {
        if self.other_command_running() {
            return None;
        }
        // A received IFC file first: the read-only window it opens is the whole request.
        if let Some(file) = self.open_source_request.take() {
            return Some(Source {
                store: file.clone(),
                ifc_source: Some(file),
                workspace: None,
                published: None,
                samples: self.source.samples,
                actor: None,
                environment: self.source.environment.clone(),
                author: self.source.author.clone(),
                config_dir: self.source.config_dir.clone(),
            });
        }
        let store = self.open_request.take()?;
        Some(Source {
            store,
            ifc_source: None,
            workspace: None,
            published: None,
            samples: self.source.samples,
            actor: self.source.actor.clone(),
            environment: self.source.environment.clone(),
            author: self.source.author.clone(),
            config_dir: self.source.config_dir.clone(),
        })
    }

    /// Reports a switch that failed on the menu page; the window keeps its model.
    pub(crate) fn open_failed(&mut self, why: String) {
        self.menu_note = Some(Err(why));
    }

    /// Frees the egui textures of this window (every pane and preview) before it is dropped.
    /// Freeing twice is harmless.
    pub(crate) fn release(&mut self) {
        for pane in &mut self.views.panes {
            pane.target.release(&self.state);
        }
        for (_, target) in self.views.previews.values_mut() {
            target.release(&self.state);
        }
    }

    /// The egui texture of the active pane, once its target is built.
    #[cfg(test)]
    pub(crate) fn texture_id(&self) -> Option<egui::TextureId> {
        self.views.active_pane().and_then(|p| p.target.texture())
    }

    /// The render state the window draws with.
    #[cfg(test)]
    pub(crate) fn render_state(&self) -> &eframe::egui_wgpu::RenderState {
        &self.state
    }

    /// Starts a refresh on a worker thread (the model query and the scene build); the result is
    /// applied by `poll_reload`. A refresh asked for while one runs is queued, so it still reads
    /// the store after whatever just changed it.
    fn reload(&mut self) {
        self.reloads = self.reloads.wrapping_add(1);
        if self.reload_job.is_some() {
            self.reload_queued = true;
            return;
        }
        let store = self.source.store.clone();
        // The overlay is shared with the worker so the new scene is coloured as it is built;
        // the window keeps the same Arc to recognise a stale delivery when the set changes.
        let overlay = self.colour.as_ref().map(|(_, overlay)| Arc::clone(overlay));
        let delivered = overlay.clone();
        // Only this refresh replaces `loaded`, so what it knows stays true until it is applied.
        let known = self.loaded.as_ref().map_or_else(Known::default, |l| Known {
            token: Some(l.snapshot.token().clone()),
            resident: l.uploaded.resident(),
        });
        let (tx, rx) = std::sync::mpsc::channel();
        // A source file refreshes from the file itself; a store from the verified head.
        let source_file = self.source.ifc_source.clone();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-reload".into())
            .spawn(move || {
                let reloaded = match &source_file {
                    Some(file) => source::reload_source(file, &known, overlay.as_deref()),
                    None => source::refresh_store(&store, &known, overlay.as_deref()),
                };
                let _ = tx.send(reloaded);
            });
        match spawned {
            Ok(_) => {
                self.reload_overlay = delivered;
                self.reload_job = Some(rx);
            }
            Err(_) => self.error = Some("the reload thread could not be started".into()),
        }
    }

    fn poll_reload(&mut self) {
        let Some(rx) = &self.reload_job else { return };
        let reloaded = match rx.try_recv() {
            Ok(reloaded) => reloaded,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.reload_job = None;
                self.reload_overlay = None;
                self.error = Some("the reload thread ended without a result".into());
                return;
            }
        };
        self.reload_job = None;
        // What the delivered scene was coloured with, to compare against the set the panel
        // shows now (a change during the refresh is applied to the delivery, not lost).
        let delivered = self.reload_overlay.take();
        // The listing carries the head it was read from; an unreadable listing leaves it unknown.
        self.props.observe_head(
            reloaded
                .definitions
                .as_ref()
                .ok()
                .and_then(|d| d.head.clone()),
        );
        self.reloads_finished += 1;
        if self.perf.is_some() {
            self.refresh_timings.push(reloaded.timing);
        }
        self.refresh_error = self.tools.apply_definitions(reloaded.definitions);
        if self.refresh_error.is_none()
            && let Some(digest) = self.profile_catalog.pending_select_digest.take()
            && self
                .tools
                .definitions
                .profiles
                .iter()
                .any(|c| c.digest == digest)
        {
            self.apply_profile_selection(digest);
        }
        // The body facts of a source file ride only a new snapshot: the same snapshot again
        // keeps the facts the window already holds, a failed read keeps the picture and says
        // why (issue 614).
        match reloaded.foreign {
            Some(Ok(facts)) => {
                self.foreign = Arc::new(facts);
                // A note about facts that failed earlier must not outlive the facts that
                // finally loaded (issue 614 review).
                self.foreign_note = None;
            }
            Some(Err(why)) => {
                self.foreign = Arc::new(BTreeMap::new());
                self.foreign_note = Some(why);
            }
            None => {}
        }
        let grids = reloaded.grids;
        let result = reloaded.scene.and_then(|refreshed| match refreshed {
            Refreshed::Unchanged => Ok(None),
            Refreshed::New(new) => {
                let (snapshot, scene) = *new;
                let started = Instant::now();
                // Meshes the device holds are reused, and nothing waits for the device: the
                // queue orders the writes before the next draw.
                let previous = self.loaded.as_ref().map(|l| &l.uploaded);
                let uploaded =
                    Uploaded::upload(&self.state.device, &self.state.queue, &scene, previous)?;
                self.stats.upload_ui_ns.add_duration(started.elapsed());
                self.stats.uploads.add(1);
                self.stats.upload_bytes.add(uploaded.bytes);
                // The display buffers are on the device now: keep the summary, drop the rest.
                Ok(Some(Loaded {
                    snapshot: Arc::new(snapshot),
                    summary: scene.summary(),
                    full: scene.summary(),
                    uploaded,
                }))
            }
        });
        match result {
            // The snapshot on screen again: nothing to build, upload or draw, unless the
            // default view still waits for its first framing.
            Ok(None) => {
                // An unchanged store delivers no scene, so R and Reload would keep the stale
                // book: the file's own views-only edits are adopted here too (issue 584
                // item 5), as the changed-scene delivery already does below.
                self.adopt_views_file();
                self.apply_grids(grids);
                let content = self.loaded.as_ref().is_some_and(|l| l.summary.elements > 0)
                    || !self.grid_scene.lines.is_empty();
                if let Some((target, extent)) =
                    self.loaded.as_ref().map(|l| self.grid_framing(&l.full))
                {
                    let aspect = self.aspect();
                    // An active model view keeps its own camera (V12); the default view is
                    // framed once (on its own camera when saved with its own target, see
                    // `first_framing`), then stays where the user left it.
                    let default = self.default_view_id();
                    let own_camera = self.default_view_camera(self.view_origin(), None);
                    match self
                        .views
                        .active_pane_mut()
                        .filter(|p| p.view.is_none() || p.view == default)
                    {
                        Some(pane) if pane.framed.is_none() => {
                            if std::mem::take(&mut self.keep_camera) {
                                // An undo or redo tracks the framing without fitting (issue 562
                                // item 50).
                                pane.framed = content.then_some((target, extent, aspect));
                                self.error = None;
                            } else {
                                match first_framing(pane, own_camera, target, extent, aspect) {
                                    Ok(()) => {
                                        pane.framed = content.then_some((target, extent, aspect));
                                        self.error = None;
                                    }
                                    Err(e) => self.error = Some(e.to_string()),
                                }
                            }
                        }
                        // Framed already: the framing is tracked, the camera stays.
                        Some(pane) => {
                            std::mem::take(&mut self.keep_camera);
                            pane.framed = Some((target, extent, aspect));
                            self.error = None;
                        }
                        None => {
                            std::mem::take(&mut self.keep_camera);
                            self.error = None;
                        }
                    }
                }
            }
            Ok(Some(loaded)) => {
                // A source file whose bytes changed on disk reloaded to a new pin: the window
                // says so instead of silently mixing heads (issue 614).
                if self.source.read_only()
                    && self.loaded.as_ref().is_some_and(|l| {
                        l.snapshot.pin().revision() != loaded.snapshot.pin().revision()
                    })
                {
                    self.edit_note = Some(Ok(
                        "The source file changed on disk; the window re-read it.".into(),
                    ));
                }
                // The scene may have come from a revision another process committed: take the
                // views file's own changes with it (issue 569 item 3).
                self.adopt_views_file();
                let next_grids = grids.unwrap_or_else(|error| {
                    // A failed grid read keeps the guides and the framing the window already
                    // has, so a transient CLI failure cannot reshape the view or wipe the
                    // grids (issue 562 item 50: the reset must not ride a refresh).
                    self.grid_note = Some(Err(error.to_string()));
                    self.grid_scene.clone()
                });
                let (target, extent) = if self.grids_shown() {
                    next_grids.framing(&loaded.full)
                } else {
                    loaded.full.framing()
                };
                let aspect = self.aspect();
                let default = self.default_view_id();
                // The default view is framed when it shows its first scene with something in
                // it (on its own camera when saved with its own target, see `first_framing`);
                // after that a new revision (an inserted column, an undo) keeps the user's
                // camera, carried to the new display origin in `show`. A scene the camera cannot
                // frame keeps the previous scene and shows why.
                let content = loaded.summary.elements > 0 || !next_grids.lines.is_empty();
                // The new scene's origin and reach: `show` installs them only below.
                let own_camera = self.default_view_camera(
                    loaded.summary.origin_mm,
                    Some(view_panel::scene_reach(&loaded.summary)),
                );
                let fitted = match self
                    .views
                    .active_pane_mut()
                    .filter(|p| p.view.is_none() || p.view == default)
                {
                    Some(pane) if pane.framed.is_none() => {
                        if std::mem::take(&mut self.keep_camera) {
                            // An undo or redo tracks the framing without fitting (issue 562
                            // item 50); the camera follows the new origin in `show`.
                            pane.framed = content.then_some((target, extent, aspect));
                            None
                        } else {
                            Some(first_framing(pane, own_camera, target, extent, aspect).map(
                                |()| {
                                    pane.framed = content.then_some((target, extent, aspect));
                                },
                            ))
                        }
                    }
                    // Framed already: the framing is tracked and the camera stays, carried to
                    // the new origin in `show`.
                    Some(pane) => {
                        std::mem::take(&mut self.keep_camera);
                        pane.framed = Some((target, extent, aspect));
                        None
                    }
                    None => {
                        std::mem::take(&mut self.keep_camera);
                        None
                    }
                };
                match fitted {
                    Some(Err(e)) => self.error = Some(e.to_string()),
                    Some(Ok(())) | None => {
                        self.grid_scene = next_grids;
                        self.show(loaded, fitted.is_some());
                    }
                }
            }
            // A store with no revision yet is a normal state, not an error: the definitions
            // listing treats the same NOT_FOUND the same way.
            Err(e) if source::is_no_revision(&e) => {
                self.grid_scene = crate::grid::GridScene::default();
                self.loaded = None;
                if let Some(pane) = self.views.active_pane_mut() {
                    pane.framed = None;
                }
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        // Built-in synchronous overlays (Catalogue by element kind, Part classes by `steel:class`
        // matching USD `primvars:displayColor` and Tekla class colouring): every delivery
        // re-derives the active overlay from the pinned inspection so created parts and `Class`
        // edits change colour on the very next frame with zero CLI round trips.
        if self.colour_job.is_none()
            && let Some((active_name, _)) = self.colour.as_ref()
            && let Some(loaded) = self.loaded.as_ref()
        {
            let rederived = self.derive_builtin_overlay(active_name, loaded);
            if let Some(derived) = rederived {
                let unchanged = self
                    .colour
                    .as_ref()
                    .is_some_and(|(_, overlay)| **overlay == derived);
                if !unchanged {
                    let name = active_name.clone();
                    self.colour = Some((name, Arc::new(derived)));
                }
            }
        }
        // First shown model opens coloured with no setup: store models with classed steel parts
        // default to `Part classes` (so beams, columns and plates reflect their USD `Class` right
        // away like Tekla Structures), while unclassed / IFC models fall back to `Catalogue`.
        if self.loaded.is_some()
            && self.perf.is_none()
            && !self.colour_touched
            && !self.colour_sets.has_own()
            && self.colour.is_none()
            && self.colour_job.is_none()
        {
            let default_set = if !self.grid_scene.part_classes.is_empty() {
                crate::colour_sets::CLASS_SET_NAME
            } else {
                crate::colour_sets::CATALOGUE_SET_NAME
            };
            self.colour_pick = default_set.to_owned();
            self.start_colour(default_set, true);
        }
        // The delivered scene was built with the overlay captured at spawn (V17): when the user
        // changed or cleared the set while the refresh ran, the delivery is recoloured once, so
        // stale colours can neither return after a Hide nor outlive their set behind a legend.
        if self.loaded.is_some() {
            let current = self.colour.as_ref().map(|(_, overlay)| Arc::clone(overlay));
            let stale = match (&delivered, &current) {
                (Some(built), Some(active)) => !Arc::ptr_eq(built, active),
                (Some(_), None) | (None, Some(_)) => true,
                (None, None) => false,
            } || self.views.active_hidden() != self.views.shown
                || self.views.active_representation() != self.views.shown_representation;
            if stale {
                self.recolour();
            }
        }
        self.sync_grid_selection();
        if !self.source.read_only() && self.loaded.is_some() && self.perf.is_none() {
            self.assembly_load();
            if self.source.store.is_dir() {
                self.bolt_load();
                self.weld_load();
            }
        }
        if std::mem::take(&mut self.reload_queued) {
            self.reload();
        }
    }
    /// Puts a refreshed scene on screen. Its image is drawn again either way (the window draws
    /// every frame): a scene whose bounds did not change (an edit inside them, a rename, an undo)
    /// can still differ from the last image. `fitted` says the active default view was framed
    /// on this scene just now.
    fn show(&mut self, loaded: Loaded, fitted: bool) {
        note_loaded(&self.stats, &loaded);
        // A new scene may centre on another origin: every camera keeps its framing in model
        // space (V12), so the model does not move on screen. Only an active default view framed
        // on this scene already stands in its coordinates.
        let previous = self.loaded.as_ref().map(|l| l.summary.origin_mm);
        let next = loaded.summary.origin_mm;
        let default = self.default_view_id();
        if let Some(previous) = previous.filter(|p| *p != next) {
            let active = self.views.active_pane().map(|p| p.key);
            for pane in &mut self.views.panes {
                let free = pane.view.is_none() || pane.view == default;
                if !(fitted && free && Some(pane.key) == active) {
                    pane.camera.rebase(previous, next);
                }
                if let Some((camera, _, _)) = &mut pane.spatial {
                    camera.rebase(previous, next);
                }
            }
            for camera in self.views.cameras.values_mut() {
                camera.rebase(previous, next);
            }
        }
        self.views.shown = beamcraft_engine::KindFilter::SHOW_ALL;
        self.loaded = Some(loaded);
        // A new revision may have moved or replaced the selected element: the selected-only
        // draw of every pane is rebuilt against this scene.
        for pane in &mut self.views.panes {
            pane.selected_only = ((String::new(), [0.0; 3]), None);
        }
        self.selection_edges = Default::default();
        self.error = None;
    }

    /// Registers a lookup under a new epoch; returns the flag that gives it up.
    fn begin_select(&mut self, rx: Receiver<Result<Option<Selected>, ToolError>>) -> Cancellation {
        let cancel = Cancellation::default();
        self.select_job = Some(SelectJob {
            asked: self.select_epoch.advance(),
            rx,
            cancel: cancel.clone(),
            refresh: false,
            toggle: false,
            keep_edits: false,
        });
        cancel
    }

    /// Starts a click selection on a worker: the engine's `pick` along the ray, then the details
    /// of the element it hit, from one lookup ([`command::select`]) on the snapshot on screen.
    fn start_select(&mut self, ray: crate::edit::Ray) {
        self.start_select_with_modifier(ray, false);
    }

    fn start_select_with_modifier(&mut self, ray: crate::edit::Ray, toggle: bool) {
        self.drop_grid_edit();
        if toggle {
            if self.select_job.is_some() {
                if self.pending_selection_clicks.len() < 32 {
                    self.pending_selection_clicks.push_back(ray);
                }
                return;
            }
        } else {
            self.pending_selection_clicks.clear();
            self.invalidate_select();
        }
        // The pick runs on the snapshot on screen, so a click selects what the user sees.
        let Some(snapshot) = self.loaded.as_ref().map(|l| Arc::clone(&l.snapshot)) else {
            // Nothing to hit: the click lands on empty space.
            if !toggle {
                self.empty_click();
            }
            return;
        };
        let store = self.source.store.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = self.begin_select(rx);
        if let Some(job) = &mut self.select_job {
            job.toggle = toggle;
        }
        let selection = if self.selection.assembly_select_mode() {
            self.selection
                .object_filter()
                .with(beamcraft_engine::query::pick::SelectionClass::Parts, true)
        } else {
            self.selection.object_filter()
        };
        // With an active model view only what it shows can be picked (V12).
        let view = self.views.active_view().cloned();
        // What its filter overrides hide cannot be picked either.
        let mut hidden = view
            .as_ref()
            .and_then(|v| self.views.overlays.get(&v.id))
            .map(|o| o.overlay.hidden().clone())
            .unwrap_or_default();
        hidden.extend(self.unselectable(&snapshot));
        // The display cut hides in the picture, so it hides from the pick too (issue 569 item 2).
        let cut = self.cut.clone();
        if self.source.ifc_source.is_some() {
            // The pick runs in this process and names the body from the facts the window
            // already holds: a source file has no store to look the element up in (issue
            // 614). The panel shows what the file itself reports.
            let foreign = Arc::clone(&self.foreign);
            let spawned = std::thread::Builder::new()
                .name("beamcraft-pick".into())
                .spawn(move || {
                    // The display pick of a read-only file: the foreign bodies take part
                    // (issue 614), where the engineering pick keeps them out (R01).
                    let picked = command::pick_id(
                        &snapshot,
                        &ray,
                        selection,
                        view.as_ref(),
                        Some(&hidden),
                        cut.as_ref(),
                        true,
                    );
                    let selected = picked.map(|picked| {
                        picked.map(|id| {
                            let facts = ElementId::parse(&id)
                                .ok()
                                .and_then(|eid| foreign.get(&eid).cloned());
                            let element =
                                snapshot.elements().iter().find(|e| e.id.to_string() == id);
                            Selected {
                                id: id.clone(),
                                info: Ok(crate::edit::ElementInfo {
                                    id: id.clone(),
                                    kind: "reference".into(),
                                    name: facts
                                        .as_ref()
                                        .and_then(|f| f.name.clone())
                                        .unwrap_or_default(),
                                    translation_mm: element
                                        .map(|e| e.placement_mm)
                                        .unwrap_or([0.0; 3]),
                                    contour: None,
                                }),
                                details: Err(ToolError::local(
                                    "FOREIGN_BODY",
                                    "a received IFC file reports no editable properties",
                                )),
                            }
                        })
                    });
                    let _ = tx.send(selected);
                });
            if spawned.is_err() {
                self.select_job = None;
                self.edit_note = Some(Err("the pick thread could not be started".into()));
            }
            return;
        }
        let stats = Arc::clone(&self.stats);
        let forced = self.forced_pick.take();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-pick".into())
            .spawn(move || {
                let _read = stats.select_reads.track();
                let picked = command::model_worker().and_then(|worker| {
                    if let Some(id) = forced {
                        let details = command::lookup(&worker, &store, &id, &cancel);
                        return Ok(Some(command::Selected::from_details(id, details)));
                    }
                    command::select(
                        &worker,
                        &store,
                        &snapshot,
                        &ray,
                        &cancel,
                        selection,
                        view.as_ref(),
                        Some(&hidden),
                        cut.as_ref(),
                    )
                });
                let _ = tx.send(picked);
            });
        if spawned.is_err() {
            self.select_job = None;
            self.edit_note = Some(Err("the pick thread could not be started".into()));
        }
    }

    /// Drops any lookup in flight: its result is no longer wanted (Esc, an accepted edit, a
    /// newer lookup), so its worker process is stopped as well (issue 26, finding 9).
    fn invalidate_select(&mut self) {
        self.select_epoch.advance();
        if let Some(job) = self.select_job.take() {
            job.cancel.cancel();
        }
    }

    fn poll_select(&mut self) {
        let Some(SelectJob {
            asked,
            rx,
            refresh,
            toggle,
            keep_edits,
            ..
        }) = &self.select_job
        else {
            return;
        };
        let asked = *asked;
        // A refresh after an edit must not wipe the edit's outcome from the status line: the
        // sentence "Undid the last change." vanished the moment the re-read answered (the 562
        // recheck). A user's own pick still clears it.
        let keep_note = *refresh;
        let toggle = *toggle;
        let keep_edits = *keep_edits;
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError {
                code: "CLI_FAILED".into(),
                message: "the pick thread ended without a result".into(),
            }),
        };
        self.select_job = None;
        self.selects_finished += 1;
        if !self.select_epoch.is_current(asked) {
            return;
        }
        // A source file pick carries no detail reading (there is no store to read), so its
        // missing details are not a failure: the panel shows the file's own facts.
        let read_only = self.source.read_only();
        let failed = match &result {
            Ok(None) => false,
            Ok(Some(selected)) => {
                selected.info.is_err() || (!read_only && selected.details.is_err())
            }
            Err(_) => true,
        };
        if failed {
            self.stats.select_errors.add(1);
        }
        match result {
            Ok(None) if toggle => {}
            Ok(None) => {
                self.selected_many.clear();
                self.reset_part_properties();
                self.clear_contour_corner();
                self.editor.deselect();
                self.props.clear();
                if !keep_note {
                    self.edit_note = None;
                }
                self.empty_click();
            }
            Ok(Some(Selected { id, info, details })) => {
                if toggle {
                    self.clear_contour_corner();
                    self.reset_part_properties();
                    let mut ids = self.selection_ids();
                    if let Some(at) = ids.iter().position(|selected| *selected == id) {
                        ids.remove(at);
                        self.selected_many = ids;
                        if self
                            .editor
                            .selected()
                            .is_some_and(|primary| primary.id == id)
                        {
                            self.props.clear();
                            if let Some(last) = self.selected_many.last().cloned() {
                                self.editor.select_id(last);
                                self.refresh_selection();
                            } else {
                                self.editor.deselect();
                                self.empty_click();
                            }
                        }
                        return;
                    }
                    ids.push(id.clone());
                    self.selected_many = ids;
                } else if !keep_note {
                    self.clear_contour_corner();
                    self.selected_many.clear();
                    self.reset_part_properties();
                }
                // A picked part shows its own properties. Only a new view's form stays open:
                // its picks and name are not recoverable. The levels list is closed like the
                // view panel: nothing on it is lost.
                if self.bench == workbench::Bench::Levels
                    || self.bench == workbench::Bench::View
                        && self.views.subject != crate::views::Subject::NewView
                {
                    self.set_bench(workbench::Bench::Select);
                }
                match info {
                    Ok(info) => {
                        self.editor.select(info);
                        if !keep_note {
                            self.edit_note = None;
                            self.views.drop_refusal();
                        }
                    }
                    Err(e) => match self.unreadable_kind(&id) {
                        // A kind the editor reads nothing from is not a failure: the selection
                        // names it and the panel says so plainly (issue 562 item 15).
                        Some((kind, name)) => {
                            // The bolt listing names the group; when it was never loaded
                            // (the Bolts bench not opened yet) it is read now, and its
                            // arrival names the selection (the recheck of item 15).
                            let unnamed = name.is_empty();
                            self.editor.select_kind(id.clone(), kind, name);
                            if !keep_note {
                                self.edit_note = None;
                                self.views.drop_refusal();
                            }
                            if unnamed {
                                self.bolt_load();
                                self.weld_load();
                            }
                        }
                        None => {
                            self.editor.select_id(id.clone());
                            self.edit_note = Some(Err(format!("details: {e}")));
                        }
                    },
                }
                if self.props.selected() != Some(id.as_str()) {
                    self.props_note = None;
                }
                if keep_edits {
                    self.props.load_keeping_edits(&id, details);
                } else {
                    self.props.load(&id, details);
                }
                self.refresh_contour_corner();
                // Only a pick takes the whole assembly: a part chosen from a list stays alone.
                if !toggle
                    && !keep_note
                    && self.selection.assembly_select_mode()
                    && let Some(row) =
                        assembly_panel::top_assembly_of(&self.assembly.list, &id).cloned()
                {
                    self.apply_assembly_highlight(&row);
                }
            }
            Err(e) => {
                self.clear_contour_corner();
                self.edit_note = Some(Err(e.to_string()));
            }
        }
    }

    /// A click that selected nothing shows the active pane's view in the panel, unless a new
    /// view's form is open there.
    fn empty_click(&mut self) {
        // The levels list closes like the view panel: nothing on it is lost.
        if matches!(
            self.bench,
            workbench::Bench::Select | workbench::Bench::View | workbench::Bench::Levels
        ) && self.views.subject != crate::views::Subject::NewView
        {
            self.show_view_properties();
        }
    }

    fn start_edit(&mut self, direct: Option<EditKind>) {
        if self.source.read_only() {
            self.edit_note = Some(Err(
                "Read-only: this window shows a received IFC file, there is nothing to edit."
                    .into(),
            ));
            return;
        }
        if self.other_command_running() {
            self.edit_note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        let target = Target {
            store: &self.source.store,
            workspace: self.source.workspace.as_deref(),
        };
        let edit = match direct {
            Some(kind) => match self.editor.begin_direct(kind, target) {
                Ok(edit) => edit,
                Err(e) => {
                    self.edit_note = Some(Err(e.to_string()));
                    return;
                }
            },
            None => self.editor.begin_commit(target),
        };
        let Some(edit) = edit else { return };
        self.spawn_edit(edit);
    }

    /// Runs one edit command on a worker thread; the editor is already marked busy.
    /// Undo (`true`) or redo: the revisions of the last many-part Detailing batch go as one
    /// step while nothing else changed the model since; anything else is one revision.
    pub(crate) fn step_history(&mut self, undo: bool) {
        let kind = if undo { EditKind::Undo } else { EditKind::Redo };
        let group = self
            .history_group
            .filter(|g| g.undo == undo && g.at == self.reloads && g.count > 1);
        let Some(group) = group else {
            self.start_edit(Some(kind));
            return;
        };
        if self.source.read_only() || self.other_command_running() {
            self.start_edit(Some(kind));
            return;
        }
        let target = Target {
            store: &self.source.store,
            workspace: self.source.workspace.as_deref(),
        };
        let edit = match self.editor.begin_direct(kind, target) {
            Ok(Some(edit)) => edit,
            Ok(None) => return,
            Err(e) => {
                self.edit_note = Some(Err(e.to_string()));
                return;
            }
        };
        // The finished steps reload the model once, which the group expects next.
        self.history_group = Some(HistoryGroup {
            count: group.count,
            undo: !undo,
            at: self.reloads.wrapping_add(1),
        });
        let count = group.count;
        self.spawn_edit_task(true, move || {
            let worker = command::model_worker()?;
            let mut last = None;
            for _ in 0..count {
                last = Some(command::commit_edit(&worker, edit.clone())?);
            }
            last.ok_or_else(|| ToolError::local("INVALID_ARGUMENT", "nothing to step"))
        });
    }

    fn spawn_edit(&mut self, edit: crate::edit::Edit) {
        self.spawn_edit_task(false, move || {
            command::commit_edit(&command::model_worker()?, edit)
        });
    }

    fn spawn_edit_task(
        &mut self,
        may_commit_partially: bool,
        task: impl FnOnce() -> Result<Edited, ToolError> + Send + 'static,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.edit_job = Some(EditJob {
            rx,
            may_commit_partially,
        });
        self.edit_note = None;
        let spawned = std::thread::Builder::new()
            .name("beamcraft-edit".into())
            .spawn(move || {
                let _ = tx.send(task());
            });
        if spawned.is_err() {
            self.edit_job = None;
            self.editor.finish();
            self.edit_note = Some(Err("the edit thread could not be started".into()));
        }
    }

    /// Delete the current grid, part, or assembly unit using the same engine commands as the CLI.
    fn delete_selection(&mut self) {
        if self.source.read_only() {
            self.edit_note = Some(Err(
                "Read-only: this window shows a received IFC file, there is nothing to edit."
                    .into(),
            ));
            return;
        }
        if self.other_command_running() {
            return;
        }
        if self.grid_edit.is_none() && self.delete_point_selection() {
            return;
        }
        if let Some(edit) = &self.grid_edit {
            self.editor.select_id(edit.id.clone());
        }
        let ids = self.selection_ids();
        if ids.is_empty() {
            return;
        }
        let parsed = ids
            .iter()
            .map(|id| ElementId::parse(id))
            .collect::<Result<Vec<_>, _>>();
        let ids = match parsed {
            Ok(ids) => ids,
            Err(error) => {
                self.edit_note = Some(Err(error.to_string()));
                return;
            }
        };
        if !self.editor.begin_batch() {
            return;
        }
        let request = beamcraft_commands::worker::DeleteSelection {
            store: self.source.store.clone(),
            actor: self.source.actor.clone(),
            ids,
        };
        self.spawn_edit_task(true, move || {
            let worker = command::model_worker()?;
            let control = command::control_for(Cancellation::default())?;
            let change =
                beamcraft_commands::worker::delete_selection_at(&worker, request, &control)?;
            Ok(Edited::from_change(EditKind::Delete, change))
        });
    }

    /// Arms a copy or move by two points for the selection.
    fn arm_two_point(&mut self, kind: EditKind) {
        if kind == EditKind::Move && self.arm_selected_points_move() {
            return;
        }
        if self.editor.selected().is_none() {
            self.edit_note = Some(Err("Select an element first.".into()));
            return;
        }
        let selected_ids = self.selection_ids();
        if selected_ids.is_empty()
            || selected_ids
                .iter()
                .all(|id| self.unreadable_kind(id).is_some())
        {
            return;
        }
        if kind == EditKind::Move
            && let Some((axis, end)) = self.editor.axis_point()
            && let Some(selected) = self.editor.selected()
        {
            self.distance_input.clear();
            self.distance_aim = None;
            self.ctrl_reference = None;
            self.two_point = Some(TwoPoint {
                kind,
                from: Some(axis.world(end)),
                endpoint: Some((selected.id.clone(), end)),
                points: None,
                turn: turn_panel::Mode::Points,
            });
            self.edit_note = Some(Ok(format!(
                "Move {} point: pick its destination or enter an offset (e.g. X-800).",
                end.label()
            )));
            return;
        }
        self.two_point = Some(TwoPoint {
            kind,
            from: None,
            endpoint: None,
            points: None,
            turn: turn_panel::Mode::Points,
        });
        self.edit_note = Some(Ok(format!(
            "{}: pick the origin point (Esc cancels).",
            if kind == EditKind::Move {
                "Move"
            } else {
                "Copy"
            }
        )));
    }

    /// A click while a copy or move by two points is armed: the first is the origin, the second
    /// the destination, which runs the command.
    pub(super) fn two_point_click(&mut self, ray: crate::edit::Ray) {
        if self.two_point.is_none() {
            return;
        }
        let point = match self.creation_point(ray, false) {
            Ok(point) => point,
            Err(error) => {
                self.edit_note = Some(Err(error.message));
                return;
            }
        };
        self.accept_two_point(point);
    }

    /// Accepts a resolved world point for a two-point move or copy (from click or distance+Enter).
    pub(super) fn accept_two_point(&mut self, point: [f64; 3]) {
        let Some(armed) = self.two_point.take() else {
            return;
        };
        if armed.turn != turn_panel::Mode::Points {
            self.accept_turn_point(armed, point);
            return;
        }
        let Some(from) = armed.from else {
            self.two_point = Some(TwoPoint {
                from: Some(point),
                ..armed
            });
            self.distance_input.clear();
            self.distance_aim = None;
            self.edit_note = Some(Ok(
                "Pick destination point in view, or aim, type offset mm + Enter (Esc cancels)."
                    .into(),
            ));
            return;
        };
        self.distance_input.clear();
        self.distance_aim = None;
        self.ctrl_reference = None;
        if self.other_command_running() {
            self.edit_note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        if let Some(points) = armed.points {
            self.commit_selected_points_move(&points, from, point);
            return;
        }
        let target = crate::edit::Target {
            store: &self.source.store,
            workspace: self.source.workspace.as_deref(),
        };
        if let Some((id, end)) = armed.endpoint {
            if let Some((axis, selected_end)) = self.editor.axis_point()
                && selected_end == end
                && axis.world(end) == from
                && self.editor.selected().is_some_and(|s| s.id == id)
            {
                match self.editor.begin_axis_move(&axis, end, point, target) {
                    Ok(Some(edit)) => self.spawn_edit(edit),
                    Ok(None) => {}
                    Err(error) => self.edit_note = Some(Err(error.to_string())),
                }
            } else {
                self.edit_note =
                    Some(Err("The selected endpoint changed. Select it again.".into()));
            }
            return;
        }
        let ids = self.selection_ids();
        if armed.kind == EditKind::Copy {
            let parsed = ids
                .iter()
                .map(|id| ElementId::parse(id))
                .collect::<Result<Vec<_>, _>>();
            let sources = match parsed {
                Ok(sources) if !sources.is_empty() => sources,
                Ok(_) => return,
                Err(error) => {
                    self.edit_note = Some(Err(error.to_string()));
                    return;
                }
            };
            if !self.editor.begin_batch() {
                return;
            }
            let request = beamcraft_commands::worker::CopySelection {
                store: self.source.store.clone(),
                actor: self.source.actor.clone(),
                sources,
                transform: beamcraft_commands::transform::SelectionTransform::Move(
                    beamcraft_commands::edit::translation_between(from, point),
                ),
            };
            self.spawn_edit_task(false, move || {
                command::commit_copy_selection(&command::model_worker()?, request)
            });
            return;
        }
        if ids.len() > 1 {
            if armed.kind == EditKind::Move && from == point {
                return;
            }
            // The selection moves whole, so bolts between its parts go along.
            self.spawn_turn(
                armed.kind,
                beamcraft_commands::transform::SelectionTransform::Move(
                    beamcraft_commands::edit::translation_between(from, point),
                ),
            );
            return;
        }
        match self.editor.begin_two_point(armed.kind, from, point, target) {
            Ok(Some(edit)) => self.spawn_edit(edit),
            Ok(None) => {}
            Err(error) => self.edit_note = Some(Err(error.to_string())),
        }
    }

    fn selection_shortcuts(&mut self, ctx: &egui::Context) {
        if !ctx.egui_wants_keyboard_input()
            && !self.menu_open
            && self.publisher.phase() != Phase::Confirming
            && ctx.input(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: egui::Key::Delete,
                            pressed: true,
                            repeat: false,
                            ..
                        }
                    )
                })
            })
        {
            self.delete_selection();
        }
        // Tekla's undo and redo keys: Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z. A text field keeps them
        // for its own text.
        if !ctx.egui_wants_keyboard_input()
            && !self.menu_open
            && self.publisher.phase() != Phase::Confirming
        {
            let (redo, undo) = ctx.input_mut(|i| {
                let shift_z = egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::Z,
                );
                let redo = i.consume_shortcut(&shift_z)
                    || i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::Y,
                    ));
                let undo = i.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::Z,
                ));
                (redo, undo)
            });
            if redo {
                self.step_history(false);
            } else if undo {
                self.step_history(true);
            }
            // Ctrl+C copies and Ctrl+M moves the selection by two picked points. The window
            // turns Ctrl+C into a Copy event, so both forms count.
            let (copy, move_) = ctx.input_mut(|i| {
                let copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy))
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::C);
                let move_ = i.consume_key(egui::Modifiers::COMMAND, egui::Key::M);
                (copy, move_)
            });
            if (copy || move_) && (!move_ || !self.arm_contour_vertex_move()) {
                self.arm_two_point(if move_ {
                    EditKind::Move
                } else {
                    EditKind::Copy
                });
            }
        }
        if self.two_point.is_some()
            && !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.two_point = None;
            self.distance_input.clear();
            self.distance_aim = None;
            self.ctrl_reference = None;
            self.edit_note = Some(Ok("Cancelled.".into()));
        }
        if !ctx.egui_wants_keyboard_input() && ctx.input(|input| input.key_pressed(egui::Key::F8)) {
            self.rotation_locked = !self.rotation_locked;
            self.edit_note = Some(Ok(if self.rotation_locked {
                "Rotation locked (F8 unlocks).".into()
            } else {
                "Rotation unlocked.".into()
            }));
        }
    }

    /// The render-mode shortcuts (V16): one key per mode, the user's bindings. Ignored while a
    /// text field has the keyboard. Switching a mode changes only the drawing: the loaded
    /// snapshot, its token and the camera stay as they are.
    fn render_mode_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = ctx.input(|input| self.shortcuts.pressed(input));
        if let Some(mode) = pressed {
            self.set_active_mode(mode);
            self.save_display_switch();
        }
    }

    fn poll_edit(&mut self) {
        let Some(job) = &self.edit_job else { return };
        let may_commit_partially = job.may_commit_partially;
        let result = match job.rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "the edit thread ended without a result",
            )),
        };
        self.edit_job = None;
        self.editor.finish();
        match result {
            Ok(done) => {
                // A lookup that started before this edit describes the element as it was.
                self.invalidate_select();
                // Undo and redo reshape the scene but move no model point the user chose, and
                // a move, copy or delete acts on what the user is looking at: the refreshed
                // view keeps the camera and only tracks the framing (issue 562 item 50 and its
                // recheck).
                self.keep_camera = true;
                self.reload();
                self.edit_note = Some(Ok(format!("{}.", done.kind.done())));
                self.editor.clear_axis_point();
                match done.kind {
                    EditKind::Delete => {
                        self.editor.deselect();
                        self.selected_many.clear();
                        self.props.clear();
                        self.grid_edit = None;
                        self.grid_form = crate::grid::GridForm::default();
                        self.set_bench(workbench::Bench::Select);
                    }
                    // The element may have moved, or the undo may have removed it: ask again.
                    _ => {
                        self.refresh_selection();
                        if matches!(self.bench, workbench::Bench::Move | workbench::Bench::Copy) {
                            self.set_bench(workbench::Bench::Select);
                        }
                    }
                }
                self.refresh_status();
            }
            Err(e) => {
                if self.grid_edit.is_some() {
                    self.grid_note = Some(Err(e.to_string()));
                    self.editor.deselect();
                }
                if may_commit_partially || e.code == "OUTCOME_UNKNOWN" {
                    self.invalidate_select();
                    self.reload();
                    self.refresh_selection();
                    self.refresh_status();
                }
                self.edit_note = Some(Err(e.to_string()));
            }
        }
    }

    /// Re-reads the selected element from the accepted revision (it may have moved or gone).
    fn refresh_selection(&mut self) {
        let Some(id) = self.editor.selected().map(|s| s.id.clone()) else {
            return;
        };
        // This lookup replaces any one in flight.
        self.invalidate_select();
        let store = self.source.store.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = self.begin_select(rx);
        if let Some(job) = self.select_job.as_mut() {
            job.refresh = true;
        }
        let stats = Arc::clone(&self.stats);
        let spawned = std::thread::Builder::new()
            .name("beamcraft-info".into())
            .spawn(move || {
                let _read = stats.select_reads.track();
                let details = command::model_worker()
                    .and_then(|worker| command::lookup(&worker, &store, &id, &cancel));
                // An element the revision no longer holds clears the selection; any other
                // failure keeps it selected without details, so the move form is emptied
                // rather than left with the position from before the edit.
                let reply = match &details {
                    Err(e) if e.code == "NOT_FOUND" => None,
                    _ => Some(Selected::from_details(id, details)),
                };
                let _ = tx.send(Ok(reply));
            });
        if spawned.is_err() {
            self.select_job = None;
        }
    }

    /// True while a command that writes to the store (or publishes it) is running: the property,
    /// publish and edit actions never run at the same time.
    fn other_command_running(&self) -> bool {
        self.other_command_running_pre_colour()
            || self.picker.pending()
            // The automatic default evaluation is read-only background work (issue 526): it
            // holds no lane, so opening a store never makes the tools refuse.
            || self.colour_job.as_ref().is_some_and(|job| !job.auto)
            || self.annotation.commit_job.is_some()
            || self.weld.busy()
            || self.fit.commit_job.is_some()
            || self.pass.commit_job.is_some()
            || self.bolt.commit_job.is_some()
            || self.assembly.commit_job.is_some()
            || self.numbering.approve_job.is_some()
            || self.reference.commit_job.is_some()
            || self.array.commit_job.is_some()
    }

    /// Starts the property write on the model worker.
    fn start_property_commit(&mut self) {
        if self.other_command_running() {
            self.props_note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        let Some(edit) = self.props.begin_commit(&self.source.store) else {
            return;
        };
        self.spawn_property_job(move |worker| {
            command::commit_property(worker, edit).map(|_| "Properties updated.".into())
        });
    }

    fn spawn_property_job(
        &mut self,
        run: impl FnOnce(&Path) -> Result<String, ToolError> + Send + 'static,
    ) {
        self.spawn_property_job_with_outcome(move |worker| run(worker).map(PropertyOutcome::Note));
    }

    fn spawn_selection_move(
        &mut self,
        base: String,
        changes: Vec<beamcraft_commands::worker::PropertyChange>,
        note: String,
    ) {
        let store = self.source.store.clone();
        self.spawn_property_job_with_outcome(move |worker| {
            command::commit_property_batch(worker, &store, base, changes)
                .map(|_| PropertyOutcome::SelectionMoved(note))
        });
    }

    fn spawn_property_job_with_outcome(
        &mut self,
        run: impl FnOnce(&Path) -> Result<PropertyOutcome, ToolError> + Send + 'static,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.props_job = Some(rx);
        self.props_note = None;
        let spawned = std::thread::Builder::new()
            .name("beamcraft-properties".into())
            .spawn(move || {
                let _ = tx.send(command::model_worker().and_then(|worker| run(&worker)));
            });
        if spawned.is_err() {
            self.props_job = None;
            self.props.finish();
            self.props_note = Some(Err("the command thread could not be started".into()));
        }
    }

    fn poll_props(&mut self) {
        let Some(rx) = &self.props_job else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError {
                code: "OUTCOME_UNKNOWN".into(),
                message: "the command thread ended without a result".into(),
            }),
        };
        self.props_job = None;
        self.props.finish();
        match result {
            Ok(outcome) => {
                let note = match outcome {
                    PropertyOutcome::Note(note) => note,
                    PropertyOutcome::SelectionMoved(note) => {
                        self.keep_camera = true;
                        self.editor.clear_axis_point();
                        note
                    }
                    PropertyOutcome::Corners {
                        base,
                        revision,
                        count,
                    } => {
                        self.point_selection.accept_corner_edit(&base, revision);
                        format!("Updated {count} plate corners.")
                    }
                };
                self.invalidate_select();
                self.reload();
                self.part_properties = None;
                if self.bench == workbench::Bench::Levels {
                    self.level_panel.finish_bulk_edit();
                }
                self.finish_grid_bulk_edit();
                self.finish_bulk_bolt_edit();
                self.props_note = Some(Ok(note));
                self.refresh_selection();
                self.refresh_status();
            }
            Err(e) => {
                if e.code == "INVALID_ARGUMENT" && self.has_selected_corner_properties() {
                    self.reset_selected_corner_properties();
                }
                if matches!(
                    e.code.as_str(),
                    "OUTCOME_UNKNOWN" | "BASE_REVISION_MISMATCH"
                ) {
                    self.invalidate_select();
                    self.reload();
                    self.refresh_selection();
                    self.refresh_status();
                }
                self.props_note = Some(Err(e.to_string()));
            }
        }
    }

    /// Reads the workspace status on a worker when the window can publish.
    fn refresh_status(&mut self) {
        let Some(target) = self.publisher.operation_target() else {
            return;
        };
        if self.status_job.is_some() {
            self.status_queued = true;
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-status".into())
            .spawn(move || {
                let _ = tx.send(
                    command::model_worker()
                        .and_then(|worker| command::workspace_status(&worker, target)),
                );
            });
        if spawned.is_ok() {
            self.status_job = Some(rx);
        }
    }

    fn poll_status(&mut self) {
        let Some(rx) = &self.status_job else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError {
                code: "BACKEND_UNAVAILABLE".into(),
                message: "the status thread ended without a result".into(),
            }),
        };
        self.status_job = None;
        self.publisher.set_status(result);
        if std::mem::take(&mut self.status_queued) {
            self.refresh_status();
        }
    }

    /// Runs the confirmed publication on a worker.
    fn start_publish(&mut self) {
        if self.other_command_running() {
            self.publisher.cancel();
            self.publisher.note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        let Some(target) = self.publisher.confirm() else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.publish_job = Some(rx);
        let spawned = std::thread::Builder::new()
            .name("beamcraft-publish".into())
            .spawn(move || {
                let _ = tx.send(
                    command::model_worker().and_then(|worker| command::publish(&worker, target)),
                );
            });
        if spawned.is_err() {
            self.publish_job = None;
            self.publisher.finish(Err(ToolError::local(
                "BACKEND_UNAVAILABLE",
                "the publish thread could not be started",
            )));
        }
    }

    fn poll_publish(&mut self) {
        let Some(rx) = &self.publish_job else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError {
                code: "OUTCOME_UNKNOWN".into(),
                message: "the publish thread ended without a result".into(),
            }),
        };
        self.publish_job = None;
        self.publisher.finish(result);
        self.refresh_status();
    }

    /// Re-reads the selected element and the head, so a stale reading becomes current. A
    /// source window has no element reading to refresh: the reload re-reads the file itself,
    /// and the facts panel follows it (issue 614).
    fn reread(&mut self) {
        self.invalidate_select();
        self.reload();
        if !self.source.read_only() {
            self.refresh_selection();
        }
    }

    /// Reads the shown properties again when the model moved under them, once for each head: the
    /// user is told only when that reading does not bring them up to date. What was typed and not
    /// applied stays in the form.
    fn refresh_stale_properties(&mut self) {
        if self.select_job.is_some() || self.reload_job.is_some() || self.other_command_running() {
            return;
        }
        let Some(State::Stale { head, .. }) = self.props.state() else {
            return;
        };
        if self.stale_head.as_ref() == Some(&head) {
            return;
        }
        self.stale_head = Some(head);
        self.refresh_selection();
        if let Some(job) = &mut self.select_job {
            job.keep_edits = true;
        }
    }

    /// The display kind and name of a selected element the properties editor has no details
    /// for, when the loaded snapshot knows it as such a kind: a weld or a bolt group is a
    /// connection element, named from its listing when that is loaded. `None` for anything else, whose
    /// unreadable details stay an error.
    fn unreadable_kind(&self, id: &str) -> Option<(&'static str, String)> {
        let wanted = beamcraft_model::id::ElementId::parse(id).ok()?;
        if let Some(weld) = self.weld.weld(wanted) {
            return Some(("weld", weld.name.clone()));
        }
        if let Some(group) = self.bolt.groups.iter().find(|group| group.id == wanted) {
            return Some(("bolt group", group.name.clone()));
        }
        let loaded = self.loaded.as_ref()?;
        let entry = loaded
            .snapshot
            .elements()
            .iter()
            .find(|entry| entry.id == wanted)?;
        match entry.kind {
            beamcraft_engine::ElementKind::Connection => Some(("bolt group", String::new())),
            _ => None,
        }
    }

    /// The bolt groups and welds of `snapshot` whose own switch is off. Only the listings tell
    /// the two apart, so a connection no listing names yet counts as a bolt group, as in
    /// [`Self::unreadable_kind`].
    pub(super) fn unselectable(
        &self,
        snapshot: &beamcraft_engine::ViewSnapshot,
    ) -> Vec<beamcraft_engine::ElementId> {
        use beamcraft_engine::query::pick::SelectionClass;
        let bolts = self.selection.is_on(SelectionClass::Bolts);
        let welds = self.selection.is_on(SelectionClass::Welds);
        if bolts && welds {
            return Vec::new();
        }
        snapshot
            .elements()
            .iter()
            .filter(|entry| entry.kind == beamcraft_engine::ElementKind::Connection)
            .filter(|entry| match self.weld.weld(entry.id) {
                Some(_) => !welds,
                None => !bolts,
            })
            .map(|entry| entry.id)
            .collect()
    }

    /// Selects a placed bolt or hole group directly and opens its properties on the Select bench.
    pub(super) fn select_bolt_group(&mut self, id: &str, name: &str) {
        self.select_connection(id, "bolt group", name);
    }

    /// Selects a weld or a bolt group, whose properties come from its own listing.
    fn select_connection(&mut self, id: &str, kind: &'static str, name: &str) {
        self.clear_contour_corner();
        self.selected_many.clear();
        self.reset_part_properties();
        self.editor
            .select_kind(id.to_owned(), kind, name.to_owned());
        self.edit_note = None;
        self.props_note = None;
        self.props.load(
            id,
            Err(ToolError::local(
                "NOT_A_PART",
                "the properties of a connection are read from its listing",
            )),
        );
    }

    /// The read-only properties of a picked body of a received IFC file: exactly what the
    /// file itself reports — the product's name, IFC entity, GlobalId and placed bounds, from
    /// the same `ifc-shapes` read the bundle came from (issue 614). Nothing is editable: the
    /// window of a source file writes nowhere.
    fn foreign_props_panel(&mut self, ui: &mut egui::Ui) {
        let palette = crate::theme::Palette::current(ui);
        let Some(selected) = self
            .editor
            .selected()
            .map(|s| (s.id.clone(), s.name.clone(), s.translation_mm))
        else {
            ui.add_space(crate::kit::SPACE_S);
            ui.label(
                egui::RichText::new(
                    "Click a body of the file to see what it reports: its name, IFC entity, \
                     GlobalId and bounds.",
                )
                .size(12.0)
                .color(palette.muted),
            );
            return;
        };
        crate::kit::type_box(ui, crate::theme::Icon::Block, "IFC body");
        if let Some(why) = &self.foreign_note {
            self.panel_problem = Some(why.clone());
        }
        let facts = ElementId::parse(&selected.0)
            .ok()
            .and_then(|id| self.foreign.get(&id).cloned());
        crate::kit::section(ui, "part", "Identity", true, |ui| {
            crate::kit::prop_row(ui, "Name", |ui| {
                ui.label(match facts.as_ref().and_then(|f| f.name.as_deref()) {
                    Some(name) if !name.is_empty() => name.to_owned(),
                    _ => "the file carries no Name for this product".into(),
                });
            });
            crate::kit::prop_row(ui, "Entity", |ui| {
                ui.label(
                    facts
                        .as_ref()
                        .map(|f| f.entity.clone())
                        .unwrap_or_else(|| "unknown (not reported)".into()),
                );
            });
            crate::kit::prop_row(ui, "GlobalId", |ui| {
                ui.label(
                    facts
                        .as_ref()
                        .and_then(|f| f.global_id.clone())
                        .unwrap_or_else(|| "none".into()),
                );
            });
            crate::kit::prop_row(ui, "Element", |ui| {
                ui.label(selected.0.clone());
            });
        });
        crate::kit::section(ui, "part", "Placement", true, |ui| {
            crate::kit::prop_row(ui, "Position", |ui| {
                ui.label(PointText(selected.2).to_string());
            });
        });
        crate::kit::section(ui, "part", "Bounds", true, |ui| match facts.as_ref() {
            Some(facts) => {
                crate::kit::prop_row(ui, "Min", |ui| {
                    ui.label(PointText(facts.bounds[0]).to_string());
                });
                crate::kit::prop_row(ui, "Max", |ui| {
                    ui.label(PointText(facts.bounds[1]).to_string());
                });
            }
            None => {
                ui.label(egui::RichText::new("unknown (not reported)").color(palette.muted));
            }
        });
        ui.add_space(crate::kit::SPACE_S);
        ui.label(
            egui::RichText::new(
                "Read-only: this window shows a received IFC file. Nothing is edited, saved \
                 or written anywhere.",
            )
            .size(11.0)
            .color(palette.muted),
        );
    }

    /// Finds the assembly that contains `part_id` (either as main part or member part).
    pub(crate) fn assembly_for_part(&self, part_id: &str) -> Option<&assembly_panel::AssemblyRow> {
        self.assembly
            .list
            .iter()
            .find(|a| a.main.as_deref() == Some(part_id) || a.parts.iter().any(|p| p == part_id))
    }

    /// Highlights every part belonging to `row` in the 3D viewport without changing the active
    /// primary selection if it already belongs to the assembly.
    fn apply_assembly_highlight(&mut self, row: &assembly_panel::AssemblyRow) {
        // A sub-assembly has no body: its own parts are what the view shows.
        let members = assembly_panel::leaf_parts(&self.assembly.list, row);
        if self.selected_many != members {
            self.reset_part_properties();
            self.selected_many = members;
        }
        self.assembly.shown = Some(row.id.clone());
    }

    /// Selects an assembly from the list or properties panel and highlights all its parts in 3D.
    pub(crate) fn select_assembly_row(&mut self, row: &assembly_panel::AssemblyRow) {
        self.drop_grid_edit();
        self.apply_assembly_highlight(row);
        if let Some(primary) = row.main.as_ref().or_else(|| row.parts.first()).cloned() {
            self.editor.select_id(primary);
            self.refresh_selection();
        }
    }

    /// The neutral note shown instead of an error for a selected kind the properties editor
    /// reads nothing from, or `None` when the selection is not such a kind.
    fn unsupported_kind_note(&self) -> Option<String> {
        let info = self.editor.selected()?;
        if self.props.selected() != Some(info.id.as_str())
            || !matches!(info.kind.as_str(), "bolt group" | "weld")
        {
            return None;
        }
        Some(unsupported_kind_text(&info.kind, &info.name))
    }

    fn props_panel(&mut self, ui: &mut egui::Ui) {
        if self.source.read_only() {
            self.foreign_props_panel(ui);
            return;
        }
        if self.has_selected_corner_properties() {
            self.draw_selected_corner_properties(ui);
            return;
        }
        if let Some(row) = self.shown_assembly().cloned() {
            self.assembly_properties(ui, &row);
            return;
        }
        let ids = self.selection_ids();
        if ids.len() > 1 {
            if ids.iter().all(|id| {
                self.unreadable_kind(id)
                    .is_some_and(|(kind, _)| kind == "bolt group")
            }) {
                self.multiple_bolt_properties(ui, &ids);
            } else if ids.iter().all(|id| {
                self.unreadable_kind(id)
                    .is_some_and(|(kind, _)| kind == "weld")
            }) {
                let count = ids.len().to_string();
                crate::kit::prop_info(ui, "Selected welds", Some(&count), "");
            } else {
                self.multiple_part_properties(ui, &ids);
            }
            return;
        }
        let Some(_id) = self.props.selected().map(str::to_owned) else {
            if let Some(loaded) = &self.loaded {
                ui.add_space(crate::kit::SPACE_S);
                crate::kit::section(ui, "model", "Model overview", true, |ui| {
                    let elems = loaded.snapshot.elements().len().to_string();
                    let asms = self.assembly.list.len().to_string();
                    let lvls = self.tools.definitions.levels.len().to_string();
                    crate::kit::prop_info(ui, "Elements", Some(&elems), "0");
                    crate::kit::prop_info(ui, "Assemblies", Some(&asms), "0");
                    crate::kit::prop_info(ui, "Levels", Some(&lvls), "0");
                });
            }
            return;
        };
        if self.record_panel(ui) {
            ui.add_space(crate::kit::SPACE_S);
        }
        let state = self.props.state();
        if let Some(id) = self.props.selected().map(str::to_owned)
            && let Some((kind, _)) = self.unreadable_kind(&id)
        {
            if kind == "weld" {
                self.weld_properties(ui, &id);
            } else {
                self.bolt_group_properties(ui, &id);
            }
            return;
        }
        if let (Some(State::Unknown { .. }), Some(note)) = (&state, self.unsupported_kind_note()) {
            let palette = crate::theme::Palette::current(ui);
            ui.add_space(crate::kit::SPACE_S);
            ui.label(egui::RichText::new(note).color(palette.muted));
            ui.add_space(crate::kit::SPACE_S);
            if crate::theme::button(
                ui,
                crate::theme::Kind::Secondary,
                "Edit in Bolt tool",
                !self.other_command_running(),
            )
            .clicked()
            {
                self.set_bench(workbench::Bench::Bolt);
            }
            return;
        }
        match &state {
            Some(State::Current) if self.props.head_known() => {}
            Some(State::Current) => {
                self.panel_problem =
                    Some("Could not check for model changes. Reload before applying edits.".into());
            }
            // The new reading is on its way (`refresh_stale_properties`).
            Some(State::Stale { head, .. })
                if self.select_job.is_some() || self.stale_head.as_ref() != Some(head) => {}
            Some(State::Stale { .. }) => {
                self.panel_problem =
                    Some("The model changed. Reload properties before editing.".into());
            }
            // No promise of a reload: a kind the editor reads nothing from stays unreadable.
            Some(State::Unknown { reason }) => {
                self.panel_problem = Some(format!("Properties could not be loaded: {reason}"));
            }
            None => {}
        }
        let editable = self.props.head_known() && matches!(state, Some(State::Current));
        let busy = self.props.busy() || self.other_command_running();
        let reading = matches!(&state, Some(State::Stale { head, .. })
            if self.select_job.is_some() || self.stale_head.as_ref() != Some(head));
        if !editable
            && !reading
            && state.is_some()
            && crate::theme::button(
                ui,
                crate::theme::Kind::Secondary,
                "Reload properties",
                !busy,
            )
            .clicked()
        {
            self.reread();
        }
        if self.has_corner_properties() {
            self.corner_properties(ui, editable && !busy);
            return;
        }
        if let Some(details) = self.props.details().cloned() {
            if let Some((_, count)) = &details.shared_definition {
                ui.label(format!("Shape and material edits affect all {count} shared parts. Name, position and level affect this part."));
            }
            let icon = match details.kind.as_str() {
                "beam" => crate::theme::Icon::Beam,
                "column" => crate::theme::Icon::Column,
                "plate" => crate::theme::Icon::Plate,
                _ => crate::theme::Icon::Block,
            };
            let mut kind = details.kind.clone();
            if let Some(first) = kind.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            crate::kit::type_box(ui, icon, &kind);
            let base = self.props.baseline().clone();
            let open_profile = ui
                .add_enabled_ui(editable && !busy, |ui| {
                    crate::kit::section(ui, "part", "Numbering series", false, |ui| {
                        let (prefix, start) = match details.kind.as_str() {
                            "plate" => (
                                &mut self.numbering.plate_prefix,
                                &mut self.numbering.plate_start,
                            ),
                            "column" => (
                                &mut self.numbering.column_prefix,
                                &mut self.numbering.column_start,
                            ),
                            _ => (
                                &mut self.numbering.beam_prefix,
                                &mut self.numbering.beam_start,
                            ),
                        };
                        field(ui, "Part prefix", prefix);
                        field(ui, "Start number", start);
                    });
                    part_properties::draw(
                        ui,
                        &mut self.props.form,
                        &base,
                        part_properties::Fields {
                            plate: details.is_plate(),
                            profile: !details.is_plate(),
                            position: !details.is_plate(),
                            mixed: false,
                        },
                        &self.tools.definitions,
                        &details.levels,
                    )
                })
                .inner;
            if open_profile {
                self.open_profile_catalog(profile_catalog::ProfileTarget::Properties);
            }
            crate::kit::section(ui, "part", "Quantities", true, |ui| {
                let quantities = &details.quantities;
                // The volume is a raw float and keeps the panel's display rounding. The mass
                // is the engine's own `kg_display`, already rounded the way every report
                // prints it (22.54 in the BOM, the schedule and the inspection alike), so it
                // is shown as given: re-rounding it would disagree with them.
                let engine_display = |value: f64| format!("{value}");
                for (label, number, unit, status, stored_freshness, shown) in [
                    (
                        "Volume",
                        quantities.volume_mm3,
                        "mm³",
                        quantities.volume_status.as_deref(),
                        quantities.stored_volume_freshness.as_deref(),
                        &display_round as &dyn Fn(f64) -> String,
                    ),
                    (
                        "Mass",
                        quantities.mass_kg,
                        "kg",
                        quantities.mass_status.as_deref(),
                        quantities.stored_mass_freshness.as_deref(),
                        &engine_display as &dyn Fn(f64) -> String,
                    ),
                ] {
                    let (value, unit) = match (number, status) {
                        (Some(value), Some("current")) => (shown(value), Some(unit)),
                        (Some(value), Some("stale")) => {
                            (format!("{} · out of date", shown(value)), Some(unit))
                        }
                        _ => ("Not available".to_owned(), None),
                    };
                    let value = if stored_freshness == Some("stale") {
                        format!("{value} · stored value out of date")
                    } else {
                        value
                    };
                    crate::kit::prop_value(ui, label, &value, unit);
                }
            });
            // Where a beam or column starts and ends, in world millimetres, read from the
            // accepted revision: a split or a fit moves them, and this is where they are read.
            if let Some(axis) = details.member_axis() {
                crate::kit::section(ui, "part", "Start and end points", true, |ui| {
                    for (label, end) in [
                        ("Start", crate::edit::AxisEnd::Start),
                        ("End", crate::edit::AxisEnd::End),
                    ] {
                        let [x, y, z] = axis.world(end).map(display_round);
                        crate::kit::prop_value(ui, label, &format!("{x}, {y}, {z}"), Some("mm"));
                    }
                    let [sx, sy, sz] = axis.world(crate::edit::AxisEnd::Start);
                    let [ex, ey, ez] = axis.world(crate::edit::AxisEnd::End);
                    let length = ((ex - sx).powi(2) + (ey - sy).powi(2) + (ez - sz).powi(2)).sqrt();
                    crate::kit::prop_value(ui, "Length", &display_round(length), Some("mm"));
                });
            }
            // What the part belongs to comes last, after its own properties: each link is a row
            // whose value is a button that selects it, as in the Visibility rows.
            if let Some(asm) = self.assembly_for_part(&details.id).cloned() {
                let mut select = false;
                let mut open = false;
                crate::kit::section(ui, "part", "Assembly", true, |ui| {
                    select = crate::kit::prop_button(ui, "Assembly", &asm.name);
                    let role = if asm.main.as_deref() == Some(details.id.as_str()) {
                        "Main part"
                    } else {
                        "Secondary part"
                    };
                    crate::kit::prop_info(ui, "Role", Some(role), "—");
                    let count = format!("{} part(s)", asm.parts.len());
                    crate::kit::prop_info(ui, "Members", Some(&count), "—");
                    open = crate::kit::prop_button(ui, "", "Edit");
                });
                if select {
                    self.select_assembly_row(&asm);
                }
                if open {
                    self.edit_assembly(&asm);
                }
            }
            if let Ok(part_id) = ElementId::parse(&details.id) {
                let attached: Vec<(String, String, bool)> = self
                    .bolt
                    .groups
                    .iter()
                    .filter(|group| group.parts.contains(&part_id))
                    .map(|group| {
                        (
                            group.id.to_string(),
                            group.name.clone(),
                            group.spec.hole_mode == "only",
                        )
                    })
                    .collect();
                if !attached.is_empty() {
                    let mut pick_group = None;
                    crate::kit::section(ui, "part", "Bolt & hole groups", true, |ui| {
                        for (gid, gname, hole_only) in &attached {
                            let kind_label = if *hole_only { "Holes" } else { "Bolts" };
                            if crate::kit::prop_button(ui, kind_label, gname) {
                                pick_group = Some((gid.clone(), gname.clone()));
                            }
                        }
                    });
                    if let Some((gid, gname)) = pick_group {
                        self.select_bolt_group(&gid, &gname);
                        return;
                    }
                }
                let welds: Vec<(String, String)> = self
                    .weld
                    .list
                    .iter()
                    .filter(|weld| weld.main == part_id || weld.secondary == part_id)
                    .map(|weld| (weld.id.to_string(), weld.name.clone()))
                    .collect();
                if !welds.is_empty() {
                    let mut pick = None;
                    crate::kit::section(ui, "part", "Welds", true, |ui| {
                        for weld in &welds {
                            if crate::kit::prop_button(ui, "Weld", &weld.1) {
                                pick = Some(weld.clone());
                            }
                        }
                    });
                    if let Some((id, name)) = pick {
                        self.select_weld(&id, &name);
                        return;
                    }
                }
            }
            if !editable {
                ui.label("Editing is off until the properties are current.");
            }
        }
        // The outcome of an edit is told in the status bar (`App::status_note`).
    }

    fn reset_part_properties(&mut self) {
        self.assembly.shown = None;
        self.point_selection = point_selection::State::default();
        self.part_properties = None;
        self.finish_bulk_bolt_edit();
        if self.profile_catalog.target == profile_catalog::ProfileTarget::PartSelection {
            self.profile_catalog.open = false;
            self.profile_catalog.pending_select_digest = None;
        }
    }

    fn clear_multi_selection(&mut self) {
        self.pending_selection_clicks.clear();
        self.selected_many.clear();
        self.reset_part_properties();
    }

    fn property_actions(&mut self, ui: &mut egui::Ui) {
        if !self.has_selected_corner_properties()
            && let Some(row) = self.shown_assembly().cloned()
        {
            self.assembly_property_actions(ui, &row);
            return;
        }
        let ids = self.selection_ids();
        let bulk = ids.len() > 1;
        let group_corners = self.has_selected_corner_properties();
        let single_corner = !group_corners && !bulk && self.has_corner_properties();
        let corner_edit = self.corner_property_edit().filter(|_| single_corner);
        let editable = if group_corners {
            self.select_job.is_none()
        } else if bulk {
            self.part_properties
                .as_ref()
                .and_then(|read| read.loaded.as_ref())
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|properties| {
                    self.props.head_stamp() == Some(&properties.revision)
                        && properties.form != properties.baseline
                })
        } else {
            self.props.head_known() && matches!(self.props.state(), Some(State::Current))
        } && (!single_corner || self.corner_properties_ready());
        let can_apply = if group_corners {
            self.selected_corner_properties_changed()
        } else {
            !single_corner || corner_edit.is_some()
        };
        let busy = self.props.busy()
            || self.other_command_running()
            || (bulk && self.select_job.is_some());
        let ready = editable && !busy;
        let (apply, reset) = apply_reset(ui, ready && can_apply, ready);
        if group_corners {
            if apply {
                self.apply_selected_corner_properties();
            }
            if reset {
                self.reset_selected_corner_properties();
            }
            return;
        }
        if single_corner {
            if apply && let Some(edit) = corner_edit {
                self.start_contour_commit(edit);
            }
            if reset {
                self.reset_corner_properties();
            }
            return;
        }
        if apply {
            if bulk {
                let prepared = self
                    .part_properties
                    .as_ref()
                    .and_then(|read| read.loaded.as_ref())
                    .and_then(|result| result.as_ref().ok())
                    .map(|properties| {
                        properties
                            .prepare(&self.source.store, self.source.actor.as_deref())
                            .map(|edits| (properties.revision.manifest_digest.clone(), edits))
                    });
                match prepared {
                    Some(Ok((base, edits))) => {
                        let store = self.source.store.clone();
                        self.spawn_property_job(move |worker| {
                            command::commit_properties(worker, &store, base, edits)
                        });
                    }
                    Some(Err(error)) => self.props_note = Some(Err(error.to_string())),
                    None => {}
                }
            } else {
                match self.props.preview(&self.source.store) {
                    Ok(_) => self.start_property_commit(),
                    Err(error) => {
                        self.props.cancel();
                        self.props_note = Some(Err(error.to_string()));
                    }
                }
            }
        }
        if reset && bulk {
            self.reset_part_properties();
            self.props_note = None;
        } else if reset && let Some(details) = self.props.details().cloned() {
            let id = details.id.clone();
            self.props.load(&id, Ok(details));
            self.props_note = None;
        }
    }

    /// The confirm dialog of Publish: nothing runs until Publish is pressed in it.
    fn publish_dialog(&mut self, ctx: &egui::Context) {
        if self.publisher.phase() != Phase::Confirming {
            return;
        }
        let (mut confirm, mut cancel) = (false, false);
        egui::Window::new("Publish the workspace?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(
                    "Publish your saved workspace changes to the shared model? If the shared model has changed, publishing will stop so your work stays safe.",
                );
                ui.horizontal(|ui| {
                    confirm = ui.button("Publish").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if confirm {
            self.start_publish();
        } else if cancel {
            self.publisher.cancel();
        }
    }

    /// The V15 cut plane inspector: the form, the applied state, nothing model-touching. The
    /// outcome of a click stays until the next one, and the applied line carries the effective
    /// half-space count, so a refusal and a success are both readable afterwards (issue 569
    /// item 21).
    fn cut_panel(&mut self, ui: &mut egui::Ui) {
        crate::kit::type_box(ui, crate::theme::Icon::CutPlane, "Cut plane");
        ui.label(
            "The cut plane hides part of the model in this window only. The model, its \
             revisions and every measurement stay unchanged.",
        );
        match self.cut_form.show(ui) {
            Ok(Some(crate::cut_plane::Action::Apply(cut))) => {
                let planes = cut.effective().map_or(0, |p| p.len());
                self.cut_note = Some(Ok(format!(
                    "Cut applied: {} user plane(s), work-area box {}, {planes} effective \
                     half-space(s).",
                    cut.planes.len(),
                    if cut.area.is_some() { "on" } else { "off" },
                )));
                self.cut = Some(cut);
            }
            Ok(Some(crate::cut_plane::Action::Clear)) => {
                self.cut_note = Some(Ok("Cut removed: the whole model is visible.".into()));
                self.cut = None;
            }
            Err(error) => self.cut_note = Some(Err(error.to_string())),
            Ok(None) => {}
        }
        match &self.cut {
            Some(cut) => ui.label(format!(
                "Applied: {} user plane(s), work-area box {}, {} effective half-space(s).",
                cut.planes.len(),
                if cut.area.is_some() { "on" } else { "off" },
                cut.effective().map_or(0, |p| p.len()),
            )),
            None => ui.label("No cut: the whole model is visible."),
        };
    }

    /// Bottom action bar for `Bench::Colour`.
    fn colour_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.colour_job.is_some();
        let pick = self.colour_pick.clone();
        let has_applied = self.colour.is_some();
        let mut show = false;
        let mut hide = false;
        ui.add_space(crate::kit::SPACE_S);
        ui.separator();
        ui.add_space(crate::kit::SPACE_XS);
        ui.columns(2, |columns| {
            if let [left, right] = columns {
                show = left
                    .with_layout(
                        egui::Layout::top_down_justified(egui::Align::Center),
                        |ui| {
                            crate::theme::button(
                                ui,
                                crate::theme::Kind::Primary,
                                "Show colours",
                                !busy && !pick.is_empty(),
                            )
                            .clicked()
                        },
                    )
                    .inner;
                hide = right
                    .with_layout(
                        egui::Layout::top_down_justified(egui::Align::Center),
                        |ui| {
                            crate::theme::button(
                                ui,
                                crate::theme::Kind::Secondary,
                                "Hide colours",
                                !busy && has_applied,
                            )
                            .clicked()
                        },
                    )
                    .inner;
            }
        });
        if show {
            self.apply_colour(&pick);
        }
        if hide {
            self.clear_colour();
        }
    }

    /// The V17 colour inspector: pick a saved representation set, apply or clear the overlay.
    /// Everything here is display state: the overlay is never written to the model, and a set
    /// lives in the user's colour-sets file, not in the store.
    fn colour_panel(&mut self, ui: &mut egui::Ui) {
        crate::kit::type_box(ui, crate::theme::Icon::Palette, "Colour");
        ui.label(
            "Colour the model by a saved representation set. Colours are display only: the \
             model, its revisions and every measurement stay unchanged, and the set lives in \
             your colour-sets file, never in the model.",
        );
        let palette = crate::theme::Palette::current(ui);
        self.panel_problem = self.colour_sets_note.clone();
        let busy = self.colour_job.is_some();
        let applied = self.colour.as_ref().map(|(name, overlay)| {
            // The legend counts what this scene shows coloured. The evaluation matches the
            // model's head, which can hold an element the drawn revision does not (an
            // unpublished edit, a body the view leaves out); counting it would read as a
            // colour the viewport never shows. A membership test over the snapshot, not a
            // set of the overlay built per frame.
            let coloured = match self.loaded.as_ref() {
                Some(l) => l
                    .snapshot
                    .elements()
                    .iter()
                    .filter(|e| overlay.contains(e.id))
                    .count(),
                None => overlay.len(),
            };
            (name.clone(), coloured)
        });
        let pick = self.colour_pick.clone();
        ui.add_enabled_ui(!busy, |ui| {
            egui::ComboBox::from_id_salt("colour-set")
                .selected_text(if pick.is_empty() { "No set" } else { &pick })
                .show_ui(ui, |ui| {
                    for set in self.colour_sets.list() {
                        ui.selectable_value(&mut self.colour_pick, set.name.clone(), &set.name);
                    }
                });
        });
        if busy {
            // The colours on screen and the legend below are still the previous set while the
            // newly picked one evaluates; say so instead of reading as a contradiction.
            let pending = (!pick.is_empty()
                && applied.as_ref().is_some_and(|(name, _)| name != &pick))
            .then(|| {
                format!("Evaluating {pick}… the colours and legend shown are the previous set")
            });
            ui.label(pending.as_deref().unwrap_or("Evaluating the set…"));
        } else if let Some((name, _)) = applied
            .as_ref()
            .filter(|(name, _)| !pick.is_empty() && name != &pick)
        {
            // A set picked in the list but not shown yet: the legend below still belongs to
            // the shown set, which the note names, so it never reads as the picked set's
            // (the recheck of issue 562 item 52).
            ui.label(
                egui::RichText::new(colour_pick_pending_text(name, &pick)).color(palette.muted),
            );
        }
        // The legend of the applied set: one swatch per rule, in rule order.
        if let Some((name, coloured)) = &applied {
            ui.separator();
            match self.colour_sets.find(name) {
                Some(set) => {
                    ui.label(format!("{name}: {} element(s) coloured", coloured));
                    for rule in &set.rules {
                        ui.horizontal(|ui| {
                            let (rect, _) = ui
                                .allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                            ui.painter().rect_filled(
                                rect,
                                2.0,
                                egui::Color32::from_rgb(
                                    rule.colour[0],
                                    rule.colour[1],
                                    rule.colour[2],
                                ),
                            );
                            let mut text = crate::colour_sets::Set::describe(&rule.rule);
                            if rule.transparency > 0.0 {
                                text.push_str(&format!(
                                    ", {}% transparent",
                                    (rule.transparency * 100.0).round() as u32
                                ));
                            }
                            ui.label(text);
                        });
                    }
                }
                None => {
                    ui.label(format!(
                        "{name}: {coloured} element(s) coloured (the set is no longer in the \
                         colour-sets file)"
                    ));
                }
            }
        }
    }

    fn derive_builtin_overlay(
        &self,
        name: &str,
        loaded: &Loaded,
    ) -> Option<crate::colour_sets::Overlay> {
        if name == crate::colour_sets::CATALOGUE_SET_NAME {
            Some(crate::colour_sets::catalogue_overlay(
                loaded.snapshot.elements(),
            ))
        } else if name == crate::colour_sets::CLASS_SET_NAME
            && !self.source.read_only()
            && !self.grid_scene.part_classes.is_empty()
        {
            Some(crate::colour_sets::class_overlay(
                loaded.snapshot.elements(),
                &self.grid_scene.part_classes,
            ))
        } else {
            None
        }
    }

    /// Evaluates the named set on a worker (one paged `query-elements` per rule) and applies
    /// the resulting overlay when it answers. The model is never written: the queries are the
    /// CLI's own read-only command.
    fn apply_colour(&mut self, name: &str) {
        self.start_colour(name, false);
    }

    /// Starts a set evaluation on a worker. A user-invoked run (`auto: false`) waits for the
    /// other commands and holds the command lane while it runs; the window's own default run
    /// (`auto: true`) neither waits nor holds anything — it is read-only background work.
    fn start_colour(&mut self, name: &str, auto: bool) {
        if self.colour_job.is_some() || (self.other_command_running_pre_colour() && !auto) {
            if !auto {
                self.colour_note = Some(Err("another command is running; wait for it.".into()));
            }
            return;
        }
        // Built-in synchronous overlays (`Catalogue` from element kinds and `Part classes` from
        // the inspection's `steel:class` map) apply directly from the snapshot.
        let instant = name == crate::colour_sets::CATALOGUE_SET_NAME
            || (name == crate::colour_sets::CLASS_SET_NAME
                && !self.source.read_only()
                && !self.grid_scene.part_classes.is_empty());
        if instant {
            let Some(loaded) = self.loaded.as_ref() else {
                return;
            };
            let derived = self
                .derive_builtin_overlay(name, loaded)
                .unwrap_or_default();
            if derived.is_empty() {
                if !auto {
                    self.colour_touched = true;
                    self.colour_note = Some(Err(format!(
                        "no element in `{name}` matches: nothing to colour"
                    )));
                }
                self.colour = None;
                self.recolour();
                return;
            }
            self.colour_touched = true;
            self.colour_note = Some(Ok(format!(
                "`{name}` colours {} element(s).",
                derived.len()
            )));
            self.colour = Some((name.to_owned(), Arc::new(derived)));
            self.recolour();
            return;
        }
        // A colour set of a store is evaluated against that store's head; a source file has
        // no store, so only the built-in Catalogue applies to its bodies (issue 614).
        if self.source.read_only() {
            self.colour_note = Some(Err(format!(
                "a received IFC file has no store to evaluate `{name}` against; only the \
                 built-in `{}` set applies to its bodies",
                crate::colour_sets::CATALOGUE_SET_NAME
            )));
            return;
        }
        let Some(set) = self.colour_sets.find(name).cloned() else {
            return;
        };
        let store = self.source.store.clone();
        let manifest = self
            .loaded
            .as_ref()
            .map(|loaded| loaded.snapshot.pin().revision());
        let cancel = Cancellation::default();
        let flag = cancel.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-colour".into())
            .spawn(move || {
                let result = command::model_worker()
                    .and_then(|worker| {
                        crate::colour_sets::evaluate(&worker, &store, &set, manifest, &flag)
                    })
                    .map_err(|error| format!("{}: {}", error.code, error.message));
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.colour_note = None;
                // A started evaluation is a colour choice: the default never rides again.
                self.colour_touched = true;
                self.colour_job = Some(ColourJob {
                    set: name.to_owned(),
                    rx,
                    cancel,
                    auto,
                });
            }
            Err(error) => {
                self.colour_note = Some(Err(format!(
                    "the colour worker could not be started: {error}"
                )));
            }
        }
    }

    /// The other commands worth waiting for, without the colour job itself (which is never
    /// running when an apply is requested from the panel).
    fn other_command_running_pre_colour(&self) -> bool {
        self.props_job.is_some()
            || self.publish_job.is_some()
            || self.edit_job.is_some()
            || self.job.is_some()
            || self.grid_job.is_some()
            || self.level_panel.running()
            || self.contour.running()
            || self.profile_catalog.running()
    }

    /// True while a command that writes to the model is running: the header's Saving state.
    /// The read-only background work says nothing about saving: a catalogue read, the
    /// annotations list, a colour-set evaluation, and the reload of a change that is already
    /// written are not writes.
    fn writing_to_model(&self) -> bool {
        self.other_command_running_pre_colour()
            || self.annotation.commit_job.is_some()
            || self.weld.busy()
            || self.fit.commit_job.is_some()
            || self.pass.commit_job.is_some()
            || self.bolt.commit_job.is_some()
            || self.assembly.commit_job.is_some()
            || self.numbering.approve_job.is_some()
            || self.reference.commit_job.is_some()
            || self.array.commit_job.is_some()
    }

    /// Clears the overlay and colours nothing again. The Hide is a colour choice: the
    /// catalogue default does not return while this window shows this model.
    fn clear_colour(&mut self) {
        if let Some(job) = &self.colour_job {
            job.cancel.cancel();
        }
        self.colour_job = None;
        self.colour = None;
        self.colour_note = None;
        self.colour_touched = true;
        self.recolour();
    }

    /// Applies a finished evaluation. The controls are disabled while a job runs, so the answer
    /// is always the request the panel still shows.
    fn poll_colour(&mut self) {
        let Some(job) = &self.colour_job else { return };
        let received = match job.rx.try_recv() {
            Ok(received) => Some(received),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        let set = job.set.clone();
        let auto = job.auto;
        self.colour_job = None;
        // The automatic default matching nothing stays quiet (issue 526 review): a store the
        // three class rules do not match — only grids or construction objects, say — keeps
        // its uniform grey without an unprompted error. `colour_touched` was set at spawn,
        // so the default does not retry either. Real CLI errors stay visible either way.
        if auto && matches!(&received, Some(Ok(overlay)) if overlay.is_empty()) {
            return;
        }
        let result = match received {
            Some(Ok(overlay)) if overlay.is_empty() => {
                Err(format!("no element in `{set}` matches: nothing to colour"))
            }
            Some(Ok(overlay)) => Ok(overlay),
            Some(Err(message)) => Err(message),
            None => Err("the colour worker ended without an answer".to_string()),
        };
        match result {
            Ok(overlay) => {
                self.colour_note =
                    Some(Ok(format!("`{set}` colours {} element(s).", overlay.len())));
                self.colour = Some((set, Arc::new(overlay)));
                self.recolour();
            }
            Err(message) => {
                self.colour = None;
                self.recolour();
                self.colour_note = Some(Err(message));
            }
        }
    }

    /// Rebuilds and re-uploads the loaded scene with the current overlay (V17). Display state
    /// only: the snapshot and its token are untouched, the meshes the device holds are reused,
    /// and only the instance buffers are sent again. A quiet no-op while nothing is loaded.
    fn recolour(&mut self) {
        let Some(mut loaded) = self.loaded.take() else {
            return;
        };
        let overlay = crate::colour_sets::Overlay::with_faults(
            self.colour.as_ref().map(|(_, overlay)| &**overlay),
            self.grid_scene.bolt_faults.keys().copied(),
        );
        // The active view hides its kinds and chooses its geometry representation (V12 / U12).
        let shown = self.views.active_hidden();
        let representation = self.views.active_representation();
        let scene = crate::scene::Scene::from_snapshot_showing(
            &loaded.snapshot,
            representation,
            &loaded.uploaded.resident(),
            overlay.as_deref(),
            shown,
        );
        match scene.and_then(|scene| {
            let summary = scene.summary();
            Uploaded::upload(
                &self.state.device,
                &self.state.queue,
                &scene,
                Some(&loaded.uploaded),
            )
            .map(|uploaded| (summary, uploaded))
        }) {
            Ok((summary, uploaded)) => {
                // The drawn scene's counts and bounds follow the filter; the model's framing
                // (`full`) stays, so hiding a category cannot pull the camera in (item 19).
                loaded.summary = summary;
                loaded.uploaded = uploaded;
                self.views.shown = shown;
                self.views.shown_representation = representation;
            }
            Err(error) => {
                // The device keeps the previous scene; the overlay is reported as refused.
                self.error = Some(format!("the coloured scene was not applied: {error}"));
            }
        }
        self.loaded = Some(loaded);
    }

    /// Bottom action bar for `Bench::Move | Bench::Copy | Bench::Delete`.
    fn edit_actions(&mut self, ui: &mut egui::Ui) {
        let selected = self.editor.selected().is_some();
        let action = self.editor.action();
        let busy = self.editor.busy() || self.other_command_running();
        let primary = match action {
            EditKind::Move => "Move",
            EditKind::Copy => "Copy",
            _ => "Delete",
        };
        let done = crate::kit::actions(ui, primary, selected && !busy, "Cancel", busy);
        if done.primary {
            if action == EditKind::Delete {
                self.delete_selection();
                return;
            }
            if self.turning() {
                self.start_turn();
                return;
            }
            self.editor.work_plane = self.work_axes();
            let target = Target {
                store: &self.source.store,
                workspace: self.source.workspace.as_deref(),
            };
            match self.editor.preview(action, target) {
                Ok(_) => self.start_edit(None),
                Err(error) => {
                    self.editor.cancel();
                    self.edit_note = Some(Err(error.to_string()));
                }
            }
        }
        if done.cancel {
            self.editor.cancel();
            self.set_bench(workbench::Bench::Select);
        }
    }

    /// What Move, Copy and Delete wait for next, for the status bar.
    pub(crate) fn edit_prompt(&self) -> Option<&'static str> {
        if self.turning() && self.editor.selected().is_some() {
            return self.turn_prompt();
        }
        match &self.two_point {
            Some(two) if two.from.is_some() => Some(
                "Pick the destination point, or aim, type a length and press Enter. Esc cancels.",
            ),
            Some(_) => Some("Pick the origin point. Esc cancels."),
            None if self.editor.selected().is_none() => Some("Click the element."),
            None => None,
        }
    }

    fn edit_panel(&mut self, ui: &mut egui::Ui) {
        let (icon, kind) = match self.bench {
            workbench::Bench::Copy => (crate::theme::Icon::Copy, "Copy"),
            workbench::Bench::Delete => (crate::theme::Icon::Delete, "Delete"),
            _ => (crate::theme::Icon::Move, "Move"),
        };
        crate::kit::type_box(ui, icon, kind);
        let chosen = self
            .editor
            .selected()
            .map(|info| format!("{} {}", info.kind, info.name));
        crate::kit::prop_info(ui, "Element", chosen.as_deref(), "—");
        let selected = self.editor.selected().is_some();
        let action = self.editor.action();
        if matches!(action, EditKind::Move | EditKind::Copy) {
            ui.add_enabled_ui(selected, |ui| self.turn_mode_row(ui));
        }
        ui.add_enabled_ui(selected, |ui| match action {
            EditKind::Move | EditKind::Copy if self.turning() => self.turn_fields(ui),
            EditKind::Move => {
                let pick = egui::Button::new("Pick two points in view");
                if ui.add_enabled(self.two_point.is_none(), pick).clicked() {
                    self.arm_two_point(EditKind::Move);
                }
                match self.editor.axis_point() {
                    Some((_, end)) => {
                        ui.label(format!("New {} point in mm (absolute):", end.label()))
                    }
                    None => ui.label("New position in mm (model axes):"),
                };
                point_fields(ui, &mut self.editor.move_to);
            }
            EditKind::Copy => {
                let pick = egui::Button::new("Pick two points in view");
                if ui.add_enabled(self.two_point.is_none(), pick).clicked() {
                    self.arm_two_point(EditKind::Copy);
                }
                ui.checkbox(
                    &mut self.editor.copy_instance,
                    "Instance: share shape and material edits",
                );
                ui.label("Offset of the copy along the work plane axes, mm:");
                point_fields(ui, &mut self.editor.copy_offset);
            }
            _ => {}
        });
        // The outcome of an edit is told in the status bar (`App::status_note`).
    }

    fn start_commit(&mut self) {
        if self.other_command_running() {
            self.tool_note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        let Some(prepared) = self.tools.begin_commit(&self.source.store) else {
            return;
        };
        // A commit ends the placement: the armed start and the ghost belong to no command.
        self.beam_mode = false;
        self.beam.reset();
        self.ghost_end = None;
        self.clear_ghost();
        let (tx, rx) = std::sync::mpsc::channel();
        self.job = Some(rx);
        self.tool_note = None;
        let spawned = std::thread::Builder::new()
            .name("beamcraft-command".into())
            .spawn(move || {
                let result =
                    command::model_worker().and_then(|worker| command::commit(&worker, prepared));
                let _ = tx.send(result);
            });
        if spawned.is_err() {
            self.job = None;
            self.tools.finish();
            self.tool_note = Some(Err("the command thread could not be started".into()));
        }
    }

    fn poll_commit(&mut self) {
        let Some(rx) = &self.job else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError {
                code: "OUTCOME_UNKNOWN".into(),
                message: "the command thread ended without a result".into(),
            }),
        };
        self.job = None;
        self.tools.finish();
        self.commits_finished += 1;
        self.last_commit_ok = result.is_ok();
        match result {
            Ok(created) => {
                // A part created in the window sits where the user picked it, so it is already
                // in view: the refreshed scene keeps the camera instead of refitting a zoomed
                // view to the whole model (the recheck of issue 562 item 50).
                self.keep_camera = true;
                self.reload();
                let what = match created.kind {
                    ToolKind::Plate => "plate",
                    ToolKind::Member => "member",
                };
                if created.kind == ToolKind::Plate {
                    self.plate_draft.clear();
                    self.plate_hover = None;
                    self.tools.plate.contour.clear();
                    self.tools.plate_plane = None;
                    self.distance_input.clear();
                    self.distance_aim = None;
                    self.ctrl_reference = None;
                    self.plate_mode = self.bench == workbench::Bench::Plate;
                } else {
                    self.distance_input.clear();
                    self.distance_aim = None;
                    self.ctrl_reference = None;
                    self.beam_mode = matches!(
                        self.bench,
                        workbench::Bench::Beam | workbench::Bench::Column | workbench::Bench::Brace
                    );
                }
                self.tool_note = Some(Ok(format!(
                    "Created {what}. Pick points for the next one, or press Esc to finish."
                )));
            }
            Err(e) => {
                if e.code == "OUTCOME_UNKNOWN" {
                    self.reload();
                }
                self.tool_note = Some(Err(e.to_string()));
            }
        }
    }

    /// Creates plate number `ordinal` of a perf `edit` phase through the Create panel's own
    /// path: fill the form, preview, commit.
    fn perf_commit(&mut self, ordinal: u32) {
        self.tools.active = ToolKind::Plate;
        let form = &mut self.tools.plate;
        form.contour.clear();
        form.width = (100 + ordinal % 1000).to_string();
        form.length = "200".into();
        form.thickness = "10".into();
        form.name = format!("perf-edit-{ordinal}");
        form.material = None;
        let store = self.source.store.clone();
        let started = self.tools.preview(&store).is_ok() && {
            self.start_commit();
            self.job.is_some()
        };
        if !started {
            self.commits_finished += 1;
            self.last_commit_ok = false;
        }
    }

    /// The ray a click straight onto box element number `ordinal` of the loaded snapshot looks
    /// through: from above the centre of its bounds, straight down (box bodies are the ones a
    /// pick can hit).
    fn perf_ray(&self, ordinal: u32) -> Option<crate::edit::Ray> {
        let snapshot = &self.loaded.as_ref()?.snapshot;
        let boxes: Vec<_> = snapshot
            .elements()
            .iter()
            .filter(|e| {
                snapshot
                    .mesh_at(e.full.mesh_slot)
                    .is_some_and(|m| m.vertex_count() == 8 && m.triangle_count() == 12)
            })
            .collect();
        let count = u32::try_from(boxes.len()).ok().filter(|n| *n > 0)?;
        let element = boxes.get(usize::try_from(ordinal % count).ok()?)?;
        let b = element.full.world_bounds;
        Some(crate::edit::Ray {
            origin: [
                (b.min[0] + b.max[0]) / 2.0,
                (b.min[1] + b.max[1]) / 2.0,
                b.max[2] + 1000.0,
            ],
            direction: [0.0, 0.0, -1.0],
        })
    }

    /// One frame of the perf driver, if a run is active.
    fn perf_step(&mut self, ctx: &egui::Context, frame_cpu: Option<f32>) {
        let Some((mut run, report)) = self.perf.take() else {
            return;
        };
        let request: Request = run.step(&Observed {
            now: Instant::now(),
            reloads_finished: self.reloads_finished,
            reload_busy: self.reload_job.is_some() || self.reload_queued,
            commits_finished: self.commits_finished,
            commit_busy: self.job.is_some(),
            last_commit_ok: self.last_commit_ok,
            selects_finished: self.selects_finished,
            select_busy: self.select_job.is_some(),
            active_select_reads: self.stats.select_reads.get(),
            target: self
                .views
                .active_pane()
                .and_then(|p| p.target.size())
                .unwrap_or([0, 0]),
            frame_cpu,
            stats: self.stats.sample(),
            refresh_timings: &self.refresh_timings,
        });
        if request.reload {
            self.reload();
        }
        if let Some(ordinal) = request.commit {
            self.perf_commit(ordinal);
        }
        if let Some(ordinal) = request.select {
            match self.perf_ray(ordinal) {
                Some(ray) => self.start_select(ray),
                // Nothing to click on: count it as answered so the run goes on.
                None => self.selects_finished += 1,
            }
        }
        if let Some(ordinal) = request.cancel {
            // What Esc does, then the next click.
            self.invalidate_select();
            self.editor.deselect();
            self.props.clear();
            match self.perf_ray(ordinal + 1) {
                Some(ray) => self.start_select(ray),
                None => self.selects_finished += 1,
            }
        }
        if request.orbit
            && let Some(pane) = self.views.active_pane_mut()
            && let Err(e) = pane.camera.navigate([0.01, 0.0], [0.0; 2], 0.0)
        {
            self.error = Some(e.to_string());
        }
        // A mode phase measures its mode: the drawing style follows the driver, as a key press
        // would.
        if let Some(mode) = request.mode {
            self.set_active_mode(mode);
        }
        if let Some([width, height]) = request.resize {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(width, height)));
        }
        if request.repaint_now {
            ctx.request_repaint();
        }
        if let Some(after) = request.wake_after {
            ctx.request_repaint_after(after);
        }
        if let Some(finished) = request.finished {
            let _ = report.send(finished);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.perf = Some((run, report));
    }

    fn install_plane(&mut self, plane: Option<beamcraft_engine::work_plane::WorkPlane>) {
        self.tools.cancel();
        self.tools.plane = plane;
        self.tools.plate_plane = None;
        self.distance_input.clear();
        self.distance_aim = None;
        self.ctrl_reference = None;
        self.plate_draft.clear();
        self.plate_hover = None;
        self.tools.plate.contour.clear();
        self.plane_pick = false;
        self.beam_mode = matches!(
            self.bench,
            workbench::Bench::Beam | workbench::Bench::Column | workbench::Bench::Brace
        );
        self.beam.reset();
        self.beam_hover = None;
        self.ghost_end = None;
        self.clear_ghost();
        self.tool_note = Some(Ok(
            "Work plane updated for this session; the model is unchanged.".into(),
        ));
    }

    /// One click of the placement: the engine's front-face point on the viewed snapshot, else
    /// the ground plane. The first click arms the start, the second fills the form's endpoints.
    /// The query is bounded by the snapshot caps and runs only while placing.
    fn place_beam(&mut self, ray: crate::edit::Ray) {
        if self.other_command_running() {
            return;
        }
        let point = match self.creation_point(ray, false) {
            Ok(point) => point,
            Err(error) => {
                self.clear_member_preview();
                self.tool_note = Some(Err(error.to_string()));
                return;
            }
        };
        self.accept_member_point(point);
    }

    /// Accept a resolved cursor or numeric endpoint through the same member command path.
    fn accept_member_point(&mut self, point: [f64; 3]) {
        let point = match self.beam.start() {
            Some(start) => match self.tools.plane.map_or_else(
                || self.tools.member.axis_lock.constrain(start, point),
                |plane| plane.constrain_world(start, point, self.tools.member.axis_lock),
            ) {
                Ok(point) => point,
                Err(e) => {
                    self.clear_member_preview();
                    self.tool_note = Some(Err(e.to_string()));
                    return;
                }
            },
            None => point,
        };
        self.distance_input.clear();
        self.distance_aim = None;
        self.beam_hover = None;
        // A column is one click: the base point, and the top follows from the height or level.
        let column_base = (self.tools.member.kind == crate::tools::MemberKind::Column
            && self.beam.start().is_none())
        .then_some(point);
        if let Some(base) = column_base {
            match self
                .tools
                .member
                .column_end(base, &self.tools.definitions.levels)
            {
                Ok(top) => self.commit_member_points(base, top),
                Err(error) => {
                    self.clear_member_preview();
                    self.tool_note = Some(Err(error.to_string()));
                }
            }
            return;
        }
        match self.beam.click(point) {
            None => {
                self.clear_member_preview();
                self.tool_note = Some(Ok(format!(
                    "Start {}. Pick the end point.",
                    PointText(point)
                )));
            }
            Some((start, end)) => self.commit_member_points(start, end),
        }
    }

    /// Fills the member form from two world points and creates the member.
    fn commit_member_points(&mut self, start: [f64; 3], end: [f64; 3]) {
        let points = self.tools.plane.map(|plane| {
            plane
                .to_local(start)
                .and_then(|start| plane.to_local(end).map(|end| (start, end)))
        });
        let (start, end) = match points {
            Some(Ok(pair)) => pair,
            Some(Err(e)) => {
                self.clear_member_preview();
                self.tool_note = Some(Err(e.to_string()));
                return;
            }
            None => (start, end),
        };
        self.tools.member.set_endpoints(start, end);
        self.beam_mode = false;
        self.ghost_end = None;
        self.clear_ghost();
        self.create_from_form();
    }

    /// Rebuilds the ghost preview for the pointer's hover point: the engine's own body mesh for
    /// start -> hover, where the pointer ray meets the plane through the start parallel to the
    /// view. Display only: an axis the engine refuses simply draws no ghost, and Commit still
    /// asks the engine.
    fn clear_member_preview(&mut self) {
        self.beam_hover = None;
        self.ghost_end = None;
        self.clear_ghost();
    }

    /// Follows the pointer while a beam or column is placed: the snapped cursor (its marker is
    /// painted by `paint_member_draft`) and the ghost. A beam shows a ghost once its start is
    /// armed; a column shows one from the cursor at once, as its base is the only click.
    fn update_ghost(&mut self, view: &View, ndc: [f32; 2]) {
        let origin_mm = self
            .loaded
            .as_ref()
            .map_or([0.0; 3], |l| l.summary.origin_mm);
        let Some(ray) = ray_through(view, ndc, origin_mm) else {
            self.member_cursor = None;
            self.snap_hover = None;
            self.clear_member_preview();
            return;
        };
        let Ok((end, snap)) = self.creation_hit(ray, false) else {
            self.member_cursor = None;
            self.snap_hover = None;
            self.clear_member_preview();
            return;
        };
        self.member_cursor = Some(end);
        self.snap_hover = snap;
        let (start, end) = match self.beam.start() {
            Some(start) => {
                let constrained = match self.tools.plane {
                    Some(plane) => plane.constrain_world(start, end, self.tools.member.axis_lock),
                    None => self.tools.member.axis_lock.constrain(start, end),
                };
                let Ok(end) = constrained else {
                    self.clear_member_preview();
                    return;
                };
                self.beam_hover = Some(end);
                (start, end)
            }
            None if self.tools.member.kind == crate::tools::MemberKind::Column => {
                match self
                    .tools
                    .member
                    .column_end(end, &self.tools.definitions.levels)
                {
                    Ok(top) => (end, top),
                    Err(_) => {
                        self.clear_member_preview();
                        return;
                    }
                }
            }
            None => return,
        };
        let key = end.map(|v| v.round() as i64);
        if self.ghost_end == Some(key) && self.ghost_form.as_ref() == Some(&self.tools.member) {
            return;
        }
        self.ghost_end = Some(key);
        self.ghost_form = Some(self.tools.member.clone());
        let ghost = self.build_ghost(start, end, origin_mm);
        self.set_active_ghost(ghost.as_ref());
    }

    /// The engine's body mesh for the staged axis, when a rectangle profile is chosen and the
    /// engine accepts the inputs; `None` draws no ghost.
    fn build_ghost(
        &self,
        start: [f64; 3],
        end: [f64; 3],
        origin_mm: [f64; 3],
    ) -> Option<GhostMesh> {
        let rect = self.profile_rect()?;
        // The form's orientation text as the placement quaternion: empty is the identity the
        // commit runs, and a field that does not parse draws no ghost. A well-formed
        // quaternion the engine refuses (a non-normalized one, say) is refused below the same
        // way, so the preview never disagrees with what Commit would build.
        let orientation = crate::tools::orientation_or_identity(&self.tools.member.orientation)?;
        let authored = AuthoredMember {
            curved: false,
            id: ElementId::parse("01990000-0000-7000-8000-00000000e347").ok()?,
            kind: match self.tools.member.kind {
                crate::tools::MemberKind::Beam => ModelMemberKind::Beam,
                crate::tools::MemberKind::Column => ModelMemberKind::Column,
            },
            name: "ghost".into(),
            class: 0,
            axis_points_mm: vec![start, end],
            follow: None,
            // A profile the environment offers is named, not yet defined: the model has no digest
            // for it until the first member defines it (#840). The ghost is built from the
            // profile's extent alone, so a fixed stand-in identity draws it the same way.
            profile: self
                .tools
                .member
                .profile
                .as_deref()?
                .parse()
                .unwrap_or(beamcraft_model::digest::ContentDigest::from_bytes([0; 32])),
            roll_rad: self.tools.member.roll_radians().ok().flatten(),
            section_placement: self.tools.member.section_placement().ok()?,
            placement: Placement {
                translation_mm: [0.0; 3],
                orientation_xyzw: orientation,
            },
            material: None,
            cuts: Vec::new(),
            hole_records: Vec::new(),
        };
        let body = steel::engine::member::evaluate_member(
            &authored,
            ProfileInfo::Rectangle {
                width_mm: rect[0],
                height_mm: rect[1],
                declared_area_mm2: None,
            },
        )
        .ok()?;
        // Ghost buffers are display-only world geometry; the committed body stays local.
        let solid = body.solid.rotated_by(authored.placement.orientation_xyzw)?;
        Some(GhostMesh::of(
            solid.vertices(),
            solid.triangles(),
            origin_mm,
        ))
    }

    /// Width and height of the selected rectangle profile, for the ghost.
    fn profile_rect(&self) -> Option<[f64; 2]> {
        let digest = self.tools.member.profile.as_ref()?;
        self.tools
            .definitions
            .profiles
            .iter()
            .find(|c| &c.digest == digest)
            .and_then(|c| c.rect_mm)
    }

    /// The revision of the snapshot on screen, as Details and the menu's Project page show it;
    /// `None` while no model is loaded.
    fn revision_on_screen(&self) -> Option<String> {
        let pin = self.loaded.as_ref()?.snapshot.pin();
        let revision = pin.revision().to_string();
        Some(format!(
            "Revision {}… generation {}",
            revision.get(..12).unwrap_or(&revision),
            pin.generation()
        ))
    }

    fn info(&mut self, ui: &mut egui::Ui) {
        ui.label(format!("{:.0} FPS", self.fps));
        ui.label(&self.adapter);
        if let Some(renderer) = self.views.active_pane().and_then(|p| p.target.renderer()) {
            ui.label(format!("{}x MSAA", renderer.samples));
        }
        ui.label(format!("Render mode: {}", self.active_mode().as_token()));
        if let Some(note) = &self.shortcuts_note {
            ui.label(format!("Shortcuts: {note}"));
        }
        ui.separator();
        match &self.loaded {
            Some(l) => {
                let (meshes, instances) = l.summary.counts();
                ui.label(self.revision_on_screen().unwrap_or_default());
                ui.label(format!("Elements: {}", l.summary.elements));
                ui.label(format!("Meshes: {meshes} (instances: {instances})"));
                ui.label(format!("Triangles: {}", l.summary.triangles));
                let size = [0, 1, 2].map(|a| {
                    f64::from(l.summary.max.get(a).copied().unwrap_or(0.0))
                        - f64::from(l.summary.min.get(a).copied().unwrap_or(0.0))
                });
                ui.label(format!(
                    "Bounds: {:.3} x {:.3} x {:.3} m (model units: mm)",
                    size[0] / 1000.0,
                    size[1] / 1000.0,
                    size[2] / 1000.0
                ));
            }
            None => {
                ui.label("No model loaded");
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Navigation:");
            if ui.radio(self.preset == Preset::Mouse, "Mouse").clicked() {
                self.choose_preset(Preset::Mouse);
            }
            if ui
                .radio(self.preset == Preset::Trackpad, "Trackpad (macOS)")
                .clicked()
            {
                self.choose_preset(Preset::Trackpad);
            }
        });
        ui.label(match self.preset {
            Preset::Mouse => {
                "Left button: selection only | Middle drag: pan | Ctrl + middle drag: orbit | Wheel: zoom toward the cursor | +/-: zoom | F: fit | R: reload"
            }
            Preset::Trackpad => {
                "Drag: orbit | Shift+drag or secondary drag: pan | wheel, two-finger scroll or pinch: zoom toward the cursor | +/-: zoom | F: fit | R: reload"
            }
        });
        ui.checkbox(
            &mut self.invert_zoom,
            "Invert zoom (trackpad natural scrolling)",
        );
    }

    /// Chooses a navigation preset in the side panel and remembers it in the settings file, so
    /// the choice comes back after a restart. The choice applies to this window even when the
    /// save fails; the failure is reported where the choice was made.
    fn choose_preset(&mut self, preset: Preset) {
        self.preset = preset;
        if let Err(why) = remember_camera(self.source.config_dir.as_deref(), preset) {
            self.error = Some(why);
        }
    }

    pub(super) fn handle_escape(&mut self) {
        self.grid_line.click = None;
        self.plane_pick = false;
        // Esc closes the publish dialog or clears the Ctrl reference point first;
        // it clears the selection only when none is open.
        if self.publisher.phase() == Phase::Confirming {
            self.publisher.cancel();
        } else if self.ctrl_reference.is_some() {
            self.ctrl_reference = None;
            self.distance_input.clear();
            self.distance_aim = None;
            self.tool_note = Some(Ok("Reference point cleared.".into()));
        } else if self.finish_assembly_edit() {
            // The assembly stays selected: Esc again clears it.
        } else if !self.clear_point_selection() && !self.dismiss_contour_corner() {
            self.invalidate_select();
            self.editor.deselect();
            self.props.clear();
            self.clear_multi_selection();
            self.set_bench(workbench::Bench::Select);
            self.drop_grid_edit();
        }
    }

    fn browse(&mut self, ctx: &egui::Context, action: Browse) {
        let (choice, title, start) = match action {
            Browse::OpenIfc => (
                FileChoice::File,
                "Open an IFC file",
                self.source
                    .ifc_source
                    .as_deref()
                    .unwrap_or(&self.source.store)
                    .parent(),
            ),
            Browse::Reference => (
                FileChoice::File,
                "Select a USD reference file",
                self.source.store.parent(),
            ),
            Browse::ExportViewPresets => (FileChoice::Folder, "Export view presets to…", None),
            Browse::ImportViewPresets => (FileChoice::File, "Import view presets", None),
        };
        if let Err(error) = self.picker.start(ctx, action, choice, title, start) {
            self.browse_error(action, error);
        }
    }

    fn browse_error(&mut self, action: Browse, error: crate::dialog::DialogError) {
        match action {
            Browse::OpenIfc => self.menu_note = Some(Err(error.to_string())),
            Browse::Reference => self.reference.note = Some(Err(error.to_string())),
            Browse::ExportViewPresets | Browse::ImportViewPresets => {
                self.view_note(Err(error.to_string()))
            }
        }
    }

    fn poll_picker(&mut self) {
        let Some((action, result)) = self.picker.poll() else {
            return;
        };
        match result {
            Ok(Some(path)) => match action {
                Browse::OpenIfc => self.open_source_request = Some(path),
                Browse::Reference => {
                    self.reference.source_path = path.to_string_lossy().into_owned()
                }
                Browse::ExportViewPresets => self.export_user_presets_to(&path),
                Browse::ImportViewPresets => self.import_user_presets_from(&path),
            },
            Ok(None) => {}
            Err(error) => self.browse_error(action, error),
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // This window closes by itself on a close request; the record lives in `logic`, which
        // runs before every ui and also in the logic-only pass of a minimized or occluded
        // window, where no ui runs but the close is still accepted (issue 849). A window closed
        // by a scripted reply (`--perf-run`, `--window-shot`) prints its own reply, so what is
        // recorded here never reaches stdout.
        if ctx.input(|i| i.viewport().close_requested()) {
            crate::exit::record(crate::exit::ExitCause::CloseButton);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.picker.show_folder(ui.ctx());
        self.poll_picker();
        let picking = self.picker.pending() || self.components.is_some();
        if picking {
            ui.disable();
        }
        if let Some(appearance) = &mut self.appearance {
            appearance.poll(ui.ctx());
        }
        self.stats.frames.add(1);
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        if dt > 0.0 {
            self.fps = self.fps * 0.9 + 0.1 / dt;
        }
        let wants_text = picking || ui.ctx().egui_wants_keyboard_input();
        let (fit, reload, zoom_in, zoom_out) = ui.input(|i| {
            (
                !wants_text && i.key_pressed(egui::Key::F),
                !wants_text && i.key_pressed(egui::Key::R),
                !wants_text && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                !wants_text
                    && (!self.plate_mode || self.plate_draft.points().is_empty())
                    && (!self.beam_mode || self.beam.start().is_none())
                    && self.two_point.is_none()
                    && i.key_pressed(egui::Key::Minus),
            )
        });
        self.poll_commit();
        self.poll_grid();
        self.poll_levels();
        self.poll_annotations();
        self.poll_weld();
        self.poll_fit();
        self.refresh_record_marks();
        self.poll_pass();
        self.poll_bolt();
        self.poll_assembly();
        self.poll_numbering();
        self.poll_reference();
        self.poll_array();
        self.poll_profile_catalog();
        self.poll_contour();
        self.poll_edit();
        self.poll_props();
        self.poll_publish();
        self.poll_status();
        self.poll_select();
        if self.select_job.is_none()
            && !self.other_command_running()
            && let Some(ray) = self.pending_selection_clicks.pop_front()
        {
            self.start_select_with_modifier(ray, true);
        }
        self.poll_reload();
        self.refresh_stale_properties();
        self.poll_part_properties();
        self.poll_colour();
        if !picking {
            self.selection_shortcuts(ui.ctx());
            self.render_mode_shortcuts(ui.ctx());
            self.view_shortcuts(ui.ctx());
        }
        self.poll_view_job();
        self.poll_filter_overlays();
        self.perf_step(ui.ctx(), frame.info().cpu_usage);
        if !picking {
            self.construction_keyboard(ui.ctx());
        }
        if self.menu_open || self.command_search {
            // The search dialog and menu consume Esc before it can clear the selection.
        } else if ui.input(|i| i.key_pressed(egui::Key::Escape))
            && !(wants_text
                || self.other_command_running()
                || (self.profile_catalog.open || self.bolt_catalog.open)
                    && ui.ctx().embed_viewports())
        {
            self.handle_escape();
        }
        // Another process committed to the store: refresh, exactly as the `R` key does.
        let store_changed = self
            .store_watch
            .as_ref()
            .is_some_and(|rx| rx.try_recv().is_ok());
        if reload || store_changed {
            self.reload();
        }
        let fit = fit || std::mem::take(&mut self.pending_fit);
        if fit && let Some(l) = &self.loaded {
            let (target, extent) = self.grid_framing(&l.full);
            let aspect = self.aspect();
            if let Some(pane) = self.views.active_pane_mut()
                && let Err(e) = pane.camera.fit(target, extent, aspect)
            {
                self.error = Some(e.to_string());
            }
        }
        if self.text {
            // The inspector wraps long values within the width chosen by the user.
            self.header(ui);
            let ctx = ui.ctx().clone();
            if self.components.is_none() {
                self.command_dialog(&ctx);
            } else {
                self.component_dialog(&ctx);
            }
            if self.menu_open {
                self.menu_page(ui);
                if !ctx.embed_viewports() {
                    self.show_profile_catalog(&ctx);
                    self.show_bolt_catalog(&ctx);
                }
                return;
            }
            self.ribbon(ui);
            self.status_bar(ui);
            // Floating windows open and stay between the ribbon and the status bar (issue 562
            // item 46 and its recheck): the area left after them is where a dialog may sit.
            crate::kit::set_work_area(ui.ctx(), ui.available_rect_before_wrap());
            // Registered after the status bar, so the snap strip sits directly above it.
            self.inspector(ui);
            self.project_browser(ui);
            self.details_window(&ctx);
            self.numbering_preview_window(&ctx);
            self.show_profile_catalog(&ctx);
            self.show_bolt_catalog(&ctx);
            self.publish_dialog(&ctx);
            self.sheet_editor.window(&ctx, self.source.actor.as_deref());
            self.drawing_manager
                .observe_model(self.loaded.as_ref().map(|loaded| loaded.snapshot.pin()));
            self.drawing_manager.window(
                &ctx,
                Some(self.source.store.as_path()),
                self.source.actor.as_deref(),
            );
        }
        egui::CentralPanel::default().show(ui, |ui| {
            self.work_area(ui, zoom_in, zoom_out);
        });
        ui.ctx().request_repaint();
    }

    /// The window loop ended. A close the app saw already recorded its cause; an end with none
    /// recorded is the quit command (Cmd+Q or a menu quit), which never reaches the app as a
    /// close request. The line is printed here, because the Cmd+Q teardown never returns to
    /// `main` (issue 849).
    fn on_exit(&mut self) {
        crate::exit::record(crate::exit::ExitCause::QuitCommand);
        crate::exit::print_exit_line();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        App, Preset, Source, WATCH_INTERVAL, load_icon, revisions_token, spawn_watch, target_size,
    };

    #[test]
    fn a_bolt_group_reads_as_a_kind_without_editable_properties() {
        // Issue 562 item 15: a selected bolt group read as a red load failure with a wrong
        // reason. It is named as what it is, in a neutral note.
        assert_eq!(
            super::unsupported_kind_text("bolt group", "BG1"),
            "Bolt group BG1: this kind has no editable properties here yet."
        );
        assert_eq!(
            super::unsupported_kind_text("bolt group", ""),
            "Bolt group: this kind has no editable properties here yet."
        );
    }

    #[test]
    fn a_picked_colour_set_not_shown_yet_says_whose_legend_is_shown() {
        // The recheck of issue 562 item 52: picking a set in the list left the shown set's
        // legend under the picked name. The note names both.
        let note = super::colour_pick_pending_text("Catalogue", "Part classes");
        assert!(note.starts_with("Showing Catalogue."), "{note}");
        assert!(note.contains("applies Part classes"), "{note}");
    }

    #[test]
    fn a_committed_revision_moves_the_watch_token() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("bc-watch-test-{}-{nanos}", std::process::id()));
        let revisions = dir.join("revisions");
        // No revisions directory yet: no signal, and never an error to react to.
        assert_eq!(revisions_token(&dir), None);
        std::fs::create_dir_all(&revisions).unwrap();
        // An empty directory is the zero head: no entries, no newest name.
        assert_eq!(revisions_token(&dir), Some((0, String::new())));
        // A commit is one new record file: the token moves without trusting timestamps.
        std::fs::write(revisions.join("00000000000000000001"), b"x").unwrap();
        assert_eq!(
            revisions_token(&dir),
            Some((1, "00000000000000000001".into()))
        );
        std::fs::write(revisions.join("00000000000000000002"), b"x").unwrap();
        assert_eq!(
            revisions_token(&dir),
            Some((2, "00000000000000000002".into()))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_watch_thread_exits_when_the_owner_drops_the_shutdown() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("bc-watch-exit-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("revisions")).unwrap();
        let (_rx, shutdown, handle) = spawn_watch(dir.clone()).unwrap();
        // No filesystem change happens after this point; dropping the shutdown handle must
        // still end the thread.
        drop(shutdown);
        handle.join().expect("the watcher exits on shutdown");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_foreign_commit_wakes_the_watch_thread() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("bc-watch-wake-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("revisions")).unwrap();
        let (rx, shutdown, handle) = spawn_watch(dir.clone()).unwrap();
        // The watcher takes its first token at startup, so a commit inside that window is
        // the baseline (missed until the next one, by design). Sleep past one poll, then
        // commit: the signal must arrive.
        std::thread::sleep(WATCH_INTERVAL + std::time::Duration::from_millis(150));
        std::fs::write(dir.join("revisions").join("00000000000000000001"), b"x").unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("the watcher signals the committed head");
        drop(shutdown);
        let _ = handle.join();
        std::fs::remove_dir_all(&dir).unwrap();
    }
    use crate::Error;
    use crate::perf::RefreshTiming;
    use crate::render::Gpu;
    use crate::scene::Scene;
    use crate::source::{Refreshed, Reloaded};
    use crate::tools::ToolError;
    use beamcraft_engine::synthetic::plate_scene;
    use beamcraft_engine::{Limits, RenderMode, Representation, ViewPin, ViewSnapshot};
    use beamcraft_model::digest::Sha256;
    use eframe::egui_wgpu;
    use std::path::Path;
    use std::sync::Arc;

    /// The workspace's `beamcraft` CLI binary, found beside the running test binary through
    /// any cargo build layout: cargo ≤1.99 hardlinks tests into `target/debug/deps`, so two
    /// parents up held `target/debug/beamcraft`, while 1.100 keeps the canonical binaries in
    /// the build script's `out` directory and the fixed two-parent walk stopped finding them.
    /// Walks the ancestors instead and takes the first directory that carries the binary.
    pub(crate) fn workspace_cli() -> std::path::PathBuf {
        let cli = format!("beamcraft{}", std::env::consts::EXE_SUFFIX);
        let exe = std::env::current_exe().unwrap();
        exe.ancestors()
            .find(|dir| dir.join(&cli).is_file())
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| exe.parent().unwrap().to_path_buf())
            .join(cli)
    }

    /// The window state on the headless adapter, with no window and no CLI behind it: the
    /// refresh it starts fails and is never read, and a test hands it results itself. `None`,
    /// saying so, without a native adapter. The counters are this test's own, so parallel tests
    /// never count into each other (issue 167).
    pub(crate) fn headless() -> Option<App> {
        let gpu = match pollster::block_on(Gpu::headless()) {
            Ok(gpu) => gpu,
            Err(Error::NoAdapter) => {
                eprintln!("SKIP window test: no native wgpu adapter");
                return None;
            }
            Err(e) => panic!("adapter or device failed: {e}"),
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer =
            egui_wgpu::Renderer::new(&gpu.device, format, egui_wgpu::RendererOptions::default());
        // eframe's own constructor for windowless tests (doc-hidden; eframe is pinned).
        let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        cc.wgpu_render_state = Some(egui_wgpu::RenderState {
            adapter: gpu.adapter,
            available_adapters: Vec::new(),
            instance: wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle()),
            device: gpu.device,
            queue: gpu.queue,
            target_format: format,
            renderer: std::sync::Arc::new(egui::mutex::RwLock::new(renderer)),
        });
        let missing = std::env::temp_dir().join("beamcraft-window-test-no-cli");
        // A scratch configuration, so the user's real colour sets and shortcuts never
        // decide a window test's outcome: every window test starts from the delivered
        // presets alone.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let config =
            std::env::temp_dir().join(format!("bc-window-test-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&config).unwrap();
        let source = Source {
            store: missing.clone(),
            ifc_source: None,
            workspace: None,
            published: None,
            samples: None,
            actor: None,
            environment: None,
            author: None,
            config_dir: Some(config),
        };
        let stats = Arc::new(crate::stats::Stats::default());
        let mut app = App::new(&cc, source, stats).unwrap();
        // The refresh is forgotten, or it is read after all: `App::ui` polls it in every frame,
        // and landing in a test's own frames on a slow model worker, its failure cleared the
        // choices the test had injected (issue 907).
        app.reload_job = None;
        Some(app)
    }

    /// A window on a received IFC file (`--source FILE`), with no CLI behind it and no real
    /// file: the read-only mode the window of a source runs in (issue 614). `None` on a
    /// machine without a usable GPU adapter, like [`headless`].
    fn headless_source() -> Option<App> {
        let gpu = match pollster::block_on(Gpu::headless()) {
            Ok(gpu) => gpu,
            Err(Error::NoAdapter) => {
                eprintln!("SKIP window test: no native wgpu adapter");
                return None;
            }
            Err(e) => panic!("adapter or device failed: {e}"),
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer =
            egui_wgpu::Renderer::new(&gpu.device, format, egui_wgpu::RendererOptions::default());
        let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        cc.wgpu_render_state = Some(egui_wgpu::RenderState {
            adapter: gpu.adapter,
            available_adapters: Vec::new(),
            instance: wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle()),
            device: gpu.device,
            queue: gpu.queue,
            target_format: format,
            renderer: std::sync::Arc::new(egui::mutex::RwLock::new(renderer)),
        });
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "bc-window-source-test-{}-{nanos}",
            std::process::id()
        ));
        let file = scratch.join("joint.ifc");
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(&file, b"ISO-10303-21;").unwrap();
        let source = Source {
            store: file.clone(),
            ifc_source: Some(file),
            workspace: None,
            published: None,
            samples: None,
            actor: None,
            environment: None,
            author: None,
            config_dir: Some(scratch),
        };
        let stats = Arc::new(crate::stats::Stats::default());
        let mut app = App::new(&cc, source, stats).unwrap();
        // Its empty definitions clear a test's choices when they land: forgotten, as in
        // `headless`.
        app.reload_job = None;
        Some(app)
    }

    /// Shows `app` on its menu with text, as a user who opened the menu sees it: `App::ui` then
    /// draws the menu page and returns before the viewport.
    pub(crate) fn on_the_menu(app: &mut App) {
        app.text = true;
        app.menu_open = true;
    }

    #[test]
    fn a_source_window_switches_only_between_display_benches() {
        use super::workbench;
        let Some(mut app) = headless_source() else {
            return;
        };
        assert!(app.source.read_only());
        // Every bench whose forms write to the model refuses to switch.
        for bench in [
            workbench::Bench::Beam,
            workbench::Bench::Column,
            workbench::Bench::Plate,
            workbench::Bench::Move,
            workbench::Bench::Copy,
            workbench::Bench::Delete,
            workbench::Bench::Weld,
            workbench::Bench::Fit,
            workbench::Bench::Bolt,
            workbench::Bench::Grid,
            workbench::Bench::Levels,
            workbench::Bench::Annotations,
        ] {
            app.set_bench(bench);
            assert_eq!(
                app.bench,
                workbench::Bench::Select,
                "{bench:?} must not switch on a source window"
            );
            assert!(
                app.edit_note
                    .as_ref()
                    .is_some_and(|note| matches!(note, Err(text) if text.contains("Read-only"))),
                "{bench:?} must say the window is read-only"
            );
            app.edit_note = None;
        }
        // The display benches stay reachable.
        for bench in [
            workbench::Bench::View,
            workbench::Bench::Colour,
            workbench::Bench::CutPlane,
        ] {
            app.set_bench(bench);
            assert_eq!(app.bench, bench, "{bench:?} is display-only");
            app.set_bench(workbench::Bench::Select);
        }
        // An explicit edit (undo, delete) refuses the same way, before anything is sent.
        app.start_edit(Some(crate::edit::EditKind::Undo));
        assert!(
            app.edit_note
                .as_ref()
                .is_some_and(|note| matches!(note, Err(text) if text.contains("Read-only")))
        );
        // Reload properties has no store reading to refresh: the pick worker never starts,
        // even with a selection recorded (issue 614 review).
        app.props.load(
            "01990000-0000-7000-8000-000000000001",
            Err(ToolError::local("FOREIGN_BODY", "read-only")),
        );
        assert!(app.props.selected().is_some());
        app.reread();
        assert!(
            app.select_job.is_none(),
            "no store lookup on a source window"
        );
        // A colour set of a store has nothing to be evaluated against.
        app.start_colour("Some other set", false);
        let Some(Err(text)) = &app.colour_note else {
            panic!("expected a colour refusal, got {:?}", app.colour_note);
        };
        assert!(text.contains("no store"), "{text}");
    }

    #[test]
    fn an_open_source_request_wins_and_opens_read_only() {
        let Some(mut app) = headless_source() else {
            return;
        };
        app.open_request = Some(std::path::PathBuf::from("/m/Model A"));
        app.open_source_request = Some(std::path::PathBuf::from("/m/joint.ifc"));
        let source = app.take_open_request().unwrap();
        assert_eq!(
            source.ifc_source.as_deref(),
            Some(std::path::Path::new("/m/joint.ifc"))
        );
        assert!(source.read_only());
        assert_eq!(source.workspace, None);
        // Then the plain store request, untouched by the file one.
        let source = app.take_open_request().unwrap();
        assert_eq!(source.ifc_source, None);
        assert_eq!(source.store, std::path::PathBuf::from("/m/Model A"));
        assert!(!source.read_only());
        assert!(app.take_open_request().is_none());
    }

    #[test]
    fn open_works_in_a_source_window_without_the_library() {
        let Some(mut app) = headless_source() else {
            return;
        };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        // The tooltip delay would hide the row's answer behind a timer no test run has.
        ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.tooltip_grace_time = 0.0;
        });
        on_the_menu(&mut app);
        assert!(app.menu_open_enabled());
        let labels = app_frame(&mut app, &ctx, vec![]);
        let open = labels.iter().find(|(l, _)| l == "Open").unwrap().1;
        // Two hover frames, then read: an enabled entry draws no "Not available yet"
        // under the pointer — the row is live, not the dead end of issue 617.
        app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(open)]);
        let hovered = app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(open)]);
        assert!(
            !hovered.iter().any(|(l, _)| l == "Not available yet"),
            "the Open entry must not be disabled in a source window"
        );
        // The click itself cannot run here: it opens the same native picker the start page
        // shows, and what the picker's chosen answer sets is driven end to end by
        // `a_menu_open_in_a_source_window_replaces_the_file_read_only`.
        // A store window without the library keeps the entry off, as before.
        let Some(mut store) = headless() else {
            return;
        };
        on_the_menu(&mut store);
        store.from_library = false;
        assert!(!store.menu_open_enabled());
        store.from_library = true;
        assert!(store.menu_open_enabled());
    }

    #[test]
    fn a_menu_open_in_a_source_window_replaces_the_file_read_only() {
        use std::time::{Duration, Instant};
        // The path a Menu → Open click drives in a source window, over the real files and the
        // real CLI (issue 617): the picker's choice becomes this window's open request, Shell
        // replaces the window with the same construction `--source FILE` runs, and every fact
        // the properties panel can name is the new file's own — the old file's are gone. The
        // native picker dialog cannot be shown headlessly; the test sets what its chosen
        // answer sets (`open_source_request`), the one line between the dialog and the switch.
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ifc/plate-hole.ifc");
        // The file the picker chose: the same products renamed and one placement moved, so
        // the bytes, the display ids and every fact (name, GlobalId, bounds) are its own, and
        // no fact of the first file survives the switch.
        let chosen_bytes = String::from_utf8(std::fs::read(&fixture).unwrap())
            .unwrap()
            .replace("'PL-A'", "'WEB-A'")
            .replace("'PL-B'", "'WEB-B'")
            .replace("'01cdlm001m080000000A01'", "'01cdlm001m080000000B01'")
            .replace("'01cdlm001m080000000A02'", "'01cdlm001m080000000B02'")
            .replace(
                "#51=IFCCARTESIANPOINT((200.,0.,0.));",
                "#51=IFCCARTESIANPOINT((500.,0.,0.));",
            );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "bc-menu-open-source-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&scratch).unwrap();
        let chosen = scratch.join("web-plates.ifc");
        std::fs::write(&chosen, chosen_bytes.as_bytes()).unwrap();
        let Some(mut app) = headless_source_at(&fixture) else {
            let _ = std::fs::remove_dir_all(&scratch);
            return;
        };
        on_the_menu(&mut app);
        let old = app.texture_id().unwrap();
        app.open_source_request = Some(chosen.clone());
        // The request is consumed by Shell, the switch's only reader.
        let ctx = egui::Context::default();
        let state = app.render_state().clone();
        let mut shell = crate::shell::Shell::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            app.source.config_dir.clone(),
            None,
            Arc::new(crate::stats::Stats::default()),
        );
        shell.app = Some(app);
        let mut frame = eframe::Frame::_new_kittest();
        frame.wgpu_render_state = Some(state.clone());
        // One frame switches; the next frees the replaced window's textures.
        let run = |shell: &mut crate::shell::Shell, frame: &mut eframe::Frame| {
            ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| eframe::App::ui(shell, ui, frame),
            );
            output.drop_without_applying_deltas();
        };
        run(&mut shell, &mut frame);
        // The next frame releases the replaced window: its textures are gone.
        run(&mut shell, &mut frame);
        assert!(
            state.renderer.read().texture(&old).is_none(),
            "the old file's picture is gone"
        );
        let next = shell.app.as_ref().unwrap();
        // The switch is the `--source` construction: a fresh read-only window on the chosen
        // file, its watcher armed, nothing of the menu it was opened from carried over.
        assert!(next.from_library);
        assert!(next.source.read_only());
        assert_eq!(next.source.ifc_source.as_deref(), Some(chosen.as_path()));
        assert!(!next.menu_open);
        assert_eq!(next.open_source_request, None);
        assert!(next.store_watch.is_some(), "the new file is watched");
        // The new file's bundle loads through the real CLI.
        let settled = {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                run(&mut shell, &mut frame);
                let next = shell.app.as_ref().unwrap();
                if next.loaded.is_some() || Instant::now() > deadline {
                    break Instant::now() <= deadline;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        assert!(settled, "the chosen file's refresh never delivered a scene");
        let next = shell.app.as_ref().unwrap();
        assert!(
            next.error.is_none(),
            "the chosen file was refused: {:?}",
            next.error
        );
        // The facts are the chosen file's own: the renamed products, their new GlobalIds and
        // the moved placement — and not one fact of the first file.
        assert!(
            !next.foreign.is_empty(),
            "the chosen file's facts never loaded: {:?}",
            next.foreign_note
        );
        assert_eq!(next.foreign.len(), 2);
        let names: Vec<_> = next
            .foreign
            .values()
            .filter_map(|body| body.name.clone())
            .collect();
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"WEB-A".to_owned()) && names.contains(&"WEB-B".to_owned()));
        for body in next.foreign.values() {
            assert_eq!(body.entity, "IFCPLATE");
            assert!(
                body.global_id
                    .as_deref()
                    .is_some_and(|id| id.ends_with("B01") || id.ends_with("B02")),
                "a GlobalId of the old file leaked: {:?}",
                body.global_id
            );
        }
        let moved = next
            .foreign
            .values()
            .map(|body| body.bounds[0][0])
            .any(|min_x| min_x == 500.0);
        assert!(moved, "the moved plate kept the old placement");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn an_applied_overlay_rebuilds_the_scene_and_leaves_the_snapshot_token() {
        let Some(mut app) = headless() else { return };
        let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
        let snapshot = Arc::new(
            ViewSnapshot::build(pin, plate_scene(3, false).unwrap(), &Limits::default()).unwrap(),
        );
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        let ids: std::collections::BTreeSet<beamcraft_model::id::ElementId> =
            snapshot.elements().iter().map(|e| e.id).collect();
        app.colour = Some((
            "Test".into(),
            Arc::new(crate::colour_sets::Overlay::from_rules(vec![(
                ids,
                [0.0, 1.0, 0.0, 1.0],
            )])),
        ));
        let token = snapshot.token().clone();
        app.recolour();
        // The loaded snapshot is exactly the one shown before: the overlay is display state
        // applied to the device, never a new reading of the model.
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
        assert!(app.colour.is_some());
    }

    #[test]
    fn the_colour_legend_counts_the_elements_the_scene_shows() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        // The evaluation matched the head, which holds an element this drawn revision does
        // not: the legend counts the drawn ones only, so the two counters of one window
        // cannot disagree.
        let mut matched = app
            .loaded
            .as_ref()
            .unwrap()
            .snapshot
            .elements()
            .iter()
            .map(|e| e.id)
            .collect::<std::collections::BTreeSet<beamcraft_model::id::ElementId>>();
        let head_only =
            beamcraft_model::id::ElementId::parse("019a7bf0-0000-7000-9000-000000000042").unwrap();
        assert!(!matched.contains(&head_only), "fixture: an undrawn id");
        matched.insert(head_only);
        app.colour = Some((
            "Test".into(),
            Arc::new(crate::colour_sets::Overlay::from_rules(vec![(
                matched,
                [0.0, 1.0, 0.0, 1.0],
            )])),
        ));
        let ctx = egui::Context::default();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| app.colour_panel(ui),
        );
        let labels = output
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(t) = &shape.shape {
                    Some(t.galley.text().to_owned())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert!(
            labels.iter().any(|t| t.contains("2 element(s) coloured")),
            "the two drawn elements: {labels:?}"
        );
        assert!(
            !labels.iter().any(|t| t.contains("3 element(s) coloured")),
            "the undrawn element is not counted: {labels:?}"
        );
        output.drop_without_applying_deltas();
    }

    #[test]
    fn applying_a_set_to_an_unusable_store_reports_and_colours_nothing() {
        let Some(mut app) = headless() else { return };
        app.apply_colour(crate::colour_sets::CLASS_SET_NAME);
        assert!(app.colour_job.is_some());
        for _ in 0..250 {
            app.poll_colour();
            if app.colour_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            app.colour_job.is_none(),
            "the unusable store is reported promptly"
        );
        assert!(app.colour.is_none());
        assert!(matches!(app.colour_note, Some(Err(_))));
    }

    #[test]
    fn the_default_catalogue_set_rides_the_first_shown_scene_once() {
        let Some(mut app) = headless() else { return };
        // The test's own colour sets: a set of the user's own suppresses the default by
        // design, and this machine may carry one.
        let dir =
            std::env::temp_dir().join(format!("bc-catalogue-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        app.colour_sets = crate::colour_sets::Sets::load(Some(&dir)).0;
        assert!(!app.colour_sets.has_own());
        deliver(&mut app, refreshed(2));
        assert!(
            app.colour_job.is_none(),
            "the default is derived from the snapshot's kinds; no evaluation waits"
        );
        let (name, overlay) = app
            .colour
            .as_ref()
            .expect("the default applies without any user action");
        assert_eq!(name, crate::colour_sets::CATALOGUE_SET_NAME);
        let count = overlay.len();
        assert!(count > 0);
        // A second delivery of the same scene keeps the user's default exactly once: the set
        // was applied, not re-derived behind their back.
        deliver(&mut app, refreshed(2));
        assert_eq!(
            app.colour.as_ref().map(|(_, overlay)| overlay.len()),
            Some(count)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_empty_auto_overlay_stays_quiet_and_a_user_run_reports() {
        let Some(mut app) = headless() else { return };
        let job = |auto: bool| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(Ok(crate::colour_sets::Overlay::default())).unwrap();
            super::ColourJob {
                set: crate::colour_sets::CATALOGUE_SET_NAME.into(),
                rx,
                cancel: beamcraft_host::control::Cancellation::default(),
                auto,
            }
        };
        // The automatic default matching nothing is a quiet no-op (issue 526 review): a
        // store the three class rules do not match stays uniformly grey, with no colour
        // and no unprompted error; the touched flag from the spawn keeps it from retrying.
        app.colour_touched = true;
        app.colour_job = Some(job(true));
        app.poll_colour();
        assert!(app.colour.is_none());
        assert!(app.colour_note.is_none(), "no unprompted error");
        assert!(app.colour_job.is_none());
        assert!(app.colour_touched);
        // A user-invoked run that matches nothing still reports why.
        app.colour_job = Some(job(false));
        app.poll_colour();
        assert!(app.colour.is_none());
        assert!(matches!(app.colour_note, Some(Err(_))));
    }

    #[test]
    fn the_colour_note_counts_the_overlay_the_header_counts() {
        // Issue 584 item 10: the first delivery writes the note through the auto default,
        // a live refresh re-derives the overlay without rewriting it, and the panel showed
        // two different counts. The note is counted from the applied overlay at display
        // time, like the header.
        let Some(mut app) = headless() else { return };
        let dir =
            std::env::temp_dir().join(format!("bc-colour-note-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        // The test's own colour sets: a set of the user's own suppresses the default.
        app.colour_sets = crate::colour_sets::Sets::load(Some(&dir)).0;
        assert!(!app.colour_sets.has_own());
        let texts = |app: &mut App| {
            let ctx = egui::Context::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    app.status_bar(ui);
                    app.colour_panel(ui);
                },
            );
            let labels = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            output.drop_without_applying_deltas();
            labels
        };
        // The window opens on two coloured elements: the auto default applies and reports.
        deliver(&mut app, refreshed(2));
        assert_eq!(app.colour.as_ref().map(|(_, o)| o.len()), Some(2));
        assert!(
            matches!(app.colour_note, Some(Ok(_))),
            "{:?}",
            app.colour_note
        );
        // Another process adds two elements; the live refresh re-derives the overlay.
        deliver(&mut app, refreshed(4));
        let overlay_len = app.colour.as_ref().map(|(_, o)| o.len());
        assert_eq!(overlay_len, Some(4), "the refresh re-derived the overlay");
        app.set_bench(super::workbench::Bench::Colour);
        let labels = texts(&mut app);
        let note = labels
            .iter()
            .find(|t| t.contains("colours") && t.contains("element(s)"))
            .unwrap_or_else(|| panic!("the status bar shows the note: {labels:?}"));
        assert!(
            note.contains("4 element(s)"),
            "the note counts the applied overlay: {labels:?}"
        );
        assert!(
            labels.iter().any(|t| t.contains(": 4 element(s) coloured")),
            "the header counts the same overlay: {labels:?}"
        );
        assert!(
            !labels.iter().any(|t| t.contains("2 element(s)")),
            "no stale count survives the refresh: {labels:?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_catalogue_default_never_starts_inside_a_perf_run() {
        let Some(mut app) = headless() else { return };
        let (report_tx, _report_rx) = std::sync::mpsc::channel::<(String, bool)>();
        app.perf = Some((
            crate::perf::PerfRun::new(Vec::new(), "test".into()),
            report_tx,
        ));
        // The perf driver reloads through the same delivery hook: query-elements processes
        // started here would race the measured phases (issue 526 review).
        deliver(&mut app, refreshed(2));
        assert!(
            app.colour_job.is_none() && app.colour.is_none(),
            "the default must not start inside a perf run"
        );
    }

    #[test]
    fn a_colour_set_of_the_users_own_turns_the_catalogue_default_off() {
        let Some(mut app) = headless() else { return };
        let dir = std::env::temp_dir().join(format!(
            "bc-catalogue-own-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // One ordinary set of the user's own, exactly the file shape the panel documents.
        let bytes = beamcraft_json::Json::object([
            ("version", beamcraft_json::Json::uint(1)),
            (
                "sets",
                beamcraft_json::Json::Array(vec![beamcraft_json::Json::object([
                    ("name", beamcraft_json::Json::text("Bold plates")),
                    (
                        "rules",
                        beamcraft_json::Json::Array(vec![beamcraft_json::Json::object([
                            (
                                "rule",
                                beamcraft_json::Json::object([
                                    ("field", beamcraft_json::Json::text("class")),
                                    ("op", beamcraft_json::Json::text("eq")),
                                    ("value", beamcraft_json::Json::uint(2)),
                                ]),
                            ),
                            (
                                "colour",
                                beamcraft_json::Json::Array(vec![
                                    beamcraft_json::Json::uint(225),
                                    beamcraft_json::Json::uint(157),
                                    beamcraft_json::Json::uint(65),
                                ]),
                            ),
                            ("transparency", beamcraft_json::Json::Number("0.25".into())),
                        ])]),
                    ),
                ])]),
            ),
        ])
        .encode(&beamcraft_json::Limits::DEFAULT)
        .unwrap();
        std::fs::write(dir.join(crate::colour_sets::FILE_NAME), bytes).unwrap();
        let (sets, note) = crate::colour_sets::Sets::load(Some(&dir));
        assert!(note.is_none(), "{note:?}");
        assert!(sets.has_own());
        app.colour_sets = sets;
        deliver(&mut app, refreshed(2));
        assert!(
            app.colour_job.is_none() && app.colour.is_none(),
            "the user's own set file is the choice against the default"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hidden_catalogue_default_stays_hidden_across_refreshes() {
        let Some(mut app) = headless() else { return };
        // As if the default (or a set the user picked) were applied, then hidden.
        app.colour = Some((
            "Catalogue".into(),
            Arc::new(crate::colour_sets::Overlay::default()),
        ));
        app.clear_colour();
        assert!(app.colour.is_none());
        assert!(app.colour_touched, "a Hide is a colour choice");
        deliver(&mut app, refreshed(2));
        assert!(
            app.colour_job.is_none() && app.colour.is_none(),
            "a cleared set returns the uniform grey: the default does not return"
        );
    }

    #[test]
    fn manage_rectangular_grid_opens_form_and_cancel_does_not_change_snapshot() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        app.ribbon_tab = super::workbench::RibbonTab::Manage;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(super::inter(&ctx));
        let mut frame = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.header(ui);
                    app.ribbon(ui);
                    app.status_bar(ui);
                    app.inspector(ui);
                    app.project_browser(ui);
                    egui::CentralPanel::default().show(ui, |_| {});
                },
            );
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        Some((
                            text.galley.text().to_owned(),
                            text.pos + text.galley.size() / 2.0,
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            output.drop_without_applying_deltas();
            labels
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let labels = frame(vec![]);
        let grid = labels
            .iter()
            .find(|(text, _)| text == "Rectangular grid")
            .unwrap()
            .1;
        frame(click(grid));
        let labels = frame(vec![]);
        for expected in [
            "U family · X positions",
            "V family · Y positions",
            "Create grid",
            "Cancel",
        ] {
            assert!(
                labels.iter().any(|(text, _)| text == expected),
                "missing {expected}"
            );
        }
        let cancel = labels.iter().find(|(text, _)| text == "Cancel").unwrap().1;
        frame(click(cancel));
        frame(vec![]);
        assert_eq!(app.bench, super::workbench::Bench::Select);
        assert!(app.grid_job.is_none());
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
    }

    #[test]
    fn workspace_has_dense_entity_and_snap_strips_without_theme_or_shortcut_text() {
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        for preference in [egui::ThemePreference::Light, egui::ThemePreference::Dark] {
            ctx.set_theme(preference);
            for width in [1100.0, 1400.0] {
                let mut viewport_bottom = 0.0;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 800.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        app.header(ui);
                        app.ribbon(ui);
                        app.status_bar(ui);
                        app.inspector(ui);
                        app.project_browser(ui);
                        egui::CentralPanel::default().show(ui, |ui| {
                            viewport_bottom = ui.max_rect().bottom();
                        });
                    },
                );
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape {
                            Some(text.galley.text().to_owned())
                        } else {
                            None
                        }
                    })
                    .collect();
                let bounds: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| {
                        if let egui::Shape::Rect(shape) = &clipped.shape {
                            (shape.rect.size() == egui::vec2(24.0, 24.0)
                                && shape.rect.top() >= 748.0)
                                .then_some((shape.rect, clipped.clip_rect))
                        } else {
                            None
                        }
                    })
                    .collect();
                output.drop_without_applying_deltas();
                assert!(labels.iter().any(|label| label == "Find a command"));
                assert!(!labels.iter().any(|label| label.contains("Ctrl K")
                    || matches!(label.as_str(), "Theme" | "System" | "Light" | "Dark")));
                assert_eq!(bounds.len(), 35, "20 entity + 15 snap switches: {bounds:?}");
                assert!(
                    bounds.iter().all(|(rect, clip)| rect.left() >= 0.0
                        && rect.right() <= width
                        && clip.contains_rect(*rect)
                        && rect.top() >= viewport_bottom),
                    "toolbar switches clipped: {bounds:?}"
                );
                for (index, (a, _)) in bounds.iter().enumerate() {
                    assert!(
                        bounds
                            .iter()
                            .skip(index + 1)
                            .all(|(b, _)| !a.intersects(*b)),
                        "toolbar switches overlap"
                    );
                }
            }
        }
    }

    #[test]
    fn menu_uses_reference_categories_flat_commands_and_in_menu_new() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        app.from_library = true;
        let labels = app_frame(&mut app, &ctx, vec![]);
        for expected in [
            "Menu",
            "New",
            "Open",
            "Catalogs",
            "Profile catalog",
            "Material catalog",
            "Editors",
            "Help",
        ] {
            assert!(
                labels.iter().any(|(label, _)| label == expected),
                "Missing menu item {expected}"
            );
        }
        for removed in ["Diagnose & repair", "Extend", "Exit BeamCraft"] {
            assert!(
                !labels.iter().any(|(label, _)| label == removed),
                "Removed menu item {removed} is drawn"
            );
        }
        assert!(!labels.iter().any(|(label, _)| label == "Fit model"));
        let pos = labels.iter().find(|(label, _)| label == "New").unwrap().1;
        app_frame(&mut app, &ctx, click(pos));
        // New is a menu page: the window stays on its model.
        assert_eq!(app.menu_section, MenuSection::New);
        assert!(!app.return_to_library);
        let labels = app_frame(&mut app, &ctx, vec![]);
        for expected in ["New model", "Create and open", "Location", "Cancel"] {
            assert!(
                labels.iter().any(|(label, _)| label == expected),
                "Missing {expected} on the New page"
            );
        }
        // Esc at once, while the name suggestion may still run: it returns to the model.
        app_frame(&mut app, &ctx, escape());
        assert!(!app.menu_open);
        assert_eq!(app.menu_section, MenuSection::default());
        assert_eq!(app.open_request, None);
    }

    #[test]
    fn the_ifc_row_belongs_to_the_export_page_not_the_import_page() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        // The Import page lists IFC among its commands; its import does not exist, so the row
        // is disabled and a click neither opens the export form nor leaves the page.
        app.menu_section = MenuSection::Import;
        let ifc = app_frame(&mut app, &ctx, vec![])
            .iter()
            .find(|(label, _)| label == "IFC")
            .map(|(_, pos)| *pos)
            .expect("the Import page shows the IFC row");
        app_frame(&mut app, &ctx, click(ifc));
        assert_eq!(app.menu_section, MenuSection::Import);
        assert!(!app.menu_export_open());
        // The Export page's own IFC row opens the form.
        app.menu_section = MenuSection::Export;
        let ifc = app_frame(&mut app, &ctx, vec![])
            .iter()
            .find(|(label, _)| label == "IFC")
            .map(|(_, pos)| *pos)
            .expect("the Export page shows the IFC row");
        app_frame(&mut app, &ctx, click(ifc));
        assert!(app.menu_export_open());
    }

    #[test]
    fn escape_waits_while_a_menu_create_runs() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        app.from_library = true;
        app.menu_section = MenuSection::New;
        app.menu_new.hold_create();
        assert!(app.menu_busy());
        let labels = app_frame(&mut app, &ctx, escape());
        assert!(app.menu_open);
        assert_eq!(app.menu_section, MenuSection::New);
        let back = labels.iter().find(|(l, _)| l == "Back to model").unwrap().1;
        app_frame(&mut app, &ctx, click(back));
        assert!(
            app.menu_open,
            "Back to model is disabled while a create runs"
        );
        assert_eq!(app.menu_section, MenuSection::New);
        // Model library in the command search waits too.
        app.command_query = "Model library".into();
        app.command_search = true;
        // The search window lays itself out first; its entry is clicked once it is placed.
        app_frame(&mut app, &ctx, vec![]);
        let labels = app_frame(&mut app, &ctx, vec![]);
        let library = labels.iter().find(|(l, _)| l == "Model library").unwrap().1;
        app_frame(&mut app, &ctx, click(library));
        assert!(!app.return_to_library);
        assert!(
            app.command_search,
            "the disabled entry leaves the search open"
        );
    }

    #[test]
    fn escape_waits_while_a_menu_open_runs() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        app.from_library = true;
        app.menu_section = MenuSection::Open;
        app.menu_models.hold_open();
        assert!(app.menu_busy());
        let labels = app_frame(&mut app, &ctx, escape());
        assert!(app.menu_open);
        assert_eq!(app.menu_section, MenuSection::Open);
        let back = labels.iter().find(|(l, _)| l == "Back to model").unwrap().1;
        app_frame(&mut app, &ctx, click(back));
        assert!(
            app.menu_open,
            "Back to model is disabled while an open runs"
        );
        assert_eq!(app.menu_section, MenuSection::Open);
    }

    #[test]
    fn a_created_model_requests_the_switch() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        app.from_library = true;
        app.menu_section = MenuSection::New;
        app.menu_new.hold_create();
        app.menu_new.deliver_created(crate::start::ProjectView {
            name: "x".into(),
            path: "x".into(),
            state: "ready".into(),
            created_ms: Some(0),
            modified_ms: Some(0),
        });
        app_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.open_request, Some(std::path::PathBuf::from("x")));
        // The menu stays open: Shell either replaces the window or reports why it could not.
        assert!(app.menu_open);
        assert_eq!(app.menu_section, MenuSection::New);
        assert!(!app.menu_busy());
    }

    #[test]
    fn back_to_model_resets_the_new_page() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        app.from_library = true;
        let labels = app_frame(&mut app, &ctx, vec![]);
        let new = labels.iter().find(|(l, _)| l == "New").unwrap().1;
        app_frame(&mut app, &ctx, click(new));
        assert_eq!(app.menu_section, MenuSection::New);
        let labels = app_frame(&mut app, &ctx, vec![]);
        let back = labels.iter().find(|(l, _)| l == "Back to model").unwrap().1;
        app_frame(&mut app, &ctx, click(back));
        assert!(!app.menu_open);
        app.menu_open = true;
        let labels = app_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.menu_section, MenuSection::Catalogs);
        assert!(
            labels
                .iter()
                .any(|(l, _)| l == "Profiles, materials and components")
        );
        assert!(!labels.iter().any(|(l, _)| l == "Create and open"));
    }

    #[test]
    fn new_and_open_are_disabled_without_the_library() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        app.from_library = false;
        for entry in ["New", "Open"] {
            let labels = app_frame(&mut app, &ctx, vec![]);
            let pos = labels.iter().find(|(l, _)| l == entry).unwrap().1;
            app_frame(&mut app, &ctx, click(pos));
            assert_eq!(app.menu_section, MenuSection::Catalogs, "{entry}");
            assert_eq!(app.open_request, None, "{entry}");
            assert!(app.menu_open && !app.return_to_library, "{entry}");
        }
    }

    #[test]
    fn open_lists_recent_models_and_disables_the_open_one() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        // A scratch configuration, so the remember below never touches the user's settings.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let config =
            std::env::temp_dir().join(format!("bc-menu-open-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&config).unwrap();
        app.source.config_dir = Some(config.clone());
        on_the_menu(&mut app);
        app.from_library = true;
        // Set directly: the Open row would start a refresh of the list.
        app.menu_section = MenuSection::Open;
        let row = |name: &str, path: &std::path::Path| crate::start::ProjectView {
            name: name.into(),
            path: path.to_string_lossy().into_owned(),
            state: "ready".into(),
            created_ms: Some(0),
            modified_ms: Some(0),
        };
        let current = app.source.store.clone();
        app.menu_models.set_recent(vec![
            row("Current model", &current),
            row("Other model", &config.join("Other model")),
        ]);
        let labels = app_frame(&mut app, &ctx, vec![]);
        for name in ["Recent models", "Current model", "Other model", "Browse…"] {
            assert!(labels.iter().any(|(l, _)| l == name), "missing {name}");
        }
        assert_eq!(labels.iter().filter(|(l, _)| l == "Open now").count(), 1);
        // The open model's row is disabled.
        let current_row = labels.iter().find(|(l, _)| l == "Current model").unwrap().1;
        app_frame(&mut app, &ctx, click(current_row));
        assert!(!app.menu_models.opening());
        let other = labels.iter().find(|(l, _)| l == "Other model").unwrap().1;
        app_frame(&mut app, &ctx, click(other));
        assert!(app.menu_models.opening());
        assert!(app.menu_busy());
        // The remember is refused (no such model) and only reported on the page.
        for _ in 0..250 {
            app_frame(&mut app, &ctx, vec![]);
            if !app.menu_models.busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!app.menu_models.busy());
        assert_eq!(app.open_request, None);
        assert!(app.menu_open);
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn project_page_shows_existing_facts_and_says_what_is_missing() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        app.menu_section = MenuSection::Project;
        app.project_facts = Some(Ok(crate::library::ProjectFacts {
            name: "Nave 1".into(),
            path: "/m/Nave 1".into(),
            state: "ready".into(),
            project_id: Some("0190a0b0-0000-7000-8000-000000000000".into()),
            created_ms: Some(0),
            modified_ms: Some(0),
        }));
        let labels = app_frame(&mut app, &ctx, vec![]);
        for expected in [
            "The open model's project and this session",
            "Nave 1",
            "/m/Nave 1",
            "0190a0b0-0000-7000-8000-000000000000",
            "1970-01-01 00:00 UTC",
            "Units",
            "mm",
            "Revision on screen",
            "No model loaded",
        ] {
            assert!(
                labels.iter().any(|(l, _)| l == expected),
                "missing {expected}"
            );
        }
        assert!(
            labels
                .iter()
                .any(|(l, _)| l.contains("not stored in models yet")),
            "missing the note on project information"
        );
        // The row reads the project again, on a worker; the Details window stays closed. The
        // row is the label in the navigation, left of the page heading of the same text.
        let row = labels
            .iter()
            .find(|(l, pos)| l == "Project properties" && pos.x < 232.0)
            .unwrap()
            .1;
        // A store that cannot exist, so the read below has a known answer.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        app.source.store = std::env::temp_dir().join(format!(
            "bc-project-page-missing-{}-{nanos}",
            std::process::id()
        ));
        app.menu_section = MenuSection::Catalogs;
        let labels = app_frame(&mut app, &ctx, vec![]);
        assert!(!labels.iter().any(|(l, _)| l == "Nave 1"));
        app_frame(&mut app, &ctx, click(row));
        assert_eq!(app.menu_section, MenuSection::Project);
        assert!(app.project_job.is_some());
        assert_eq!(app.project_facts, None);
        assert!(!app.details);
        assert!(app.menu_open);
        // The test store does not exist: the read answers that it is missing.
        for _ in 0..250 {
            app_frame(&mut app, &ctx, vec![]);
            if app.project_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let Some(Ok(facts)) = app.project_facts.clone() else {
            panic!("expected the project facts, got {:?}", app.project_facts);
        };
        assert_eq!(facts.state, "missing");
        // Leaving the menu leaves the page: a reopened menu shows the default page.
        app_frame(&mut app, &ctx, escape());
        assert!(!app.menu_open);
        assert_eq!(app.menu_section, MenuSection::default());
    }

    /// One real `App::ui` frame with `events`; the centre of every text drawn.
    pub(super) fn app_frame(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Pos2)> {
        let mut eframe_frame = eframe::Frame::_new_kittest();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| eframe::App::ui(app, ui, &mut eframe_frame),
        );
        let labels = output
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape {
                    Some((
                        text.galley.text().to_owned(),
                        text.pos + text.galley.size() / 2.0,
                    ))
                } else {
                    None
                }
            })
            .collect();
        output.drop_without_applying_deltas();
        labels
    }

    /// The Esc key press event.
    fn escape() -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn profile_catalogue_can_close_while_a_profile_is_being_defined() {
        use super::profile_catalog::ProfileTarget;
        use super::workbench::Bench;

        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        app.text = true;
        app.set_bench(Bench::Beam);
        let (_reply, job) = std::sync::mpsc::channel();
        app.profile_catalog.define_job = Some(job);

        app.open_profile_catalog(ProfileTarget::MemberTool);
        app_frame(&mut app, &ctx, vec![]);
        let labels = app_frame(&mut app, &ctx, vec![]);
        let (_, close) = labels.iter().find(|(label, _)| label == "Close").unwrap();
        app_frame(&mut app, &ctx, click(*close));
        assert!(!app.profile_catalog.open);
        assert!(app.profile_catalog.running());

        app.open_profile_catalog(ProfileTarget::MemberTool);
        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, escape());
        assert!(!app.profile_catalog.open);
        assert!(app.bench == Bench::Beam);
        assert!(app.profile_catalog.running());
    }

    #[test]
    fn ctrl_click_and_apply_edits_common_beam_and_column_properties_in_one_undo_step() {
        use crate::command::element_details;
        use std::time::{Duration, Instant};

        let mut app = headless().expect("a native adapter is required for modelling acceptance");
        let cli = workspace_cli();
        let store = app
            .source
            .config_dir
            .as_ref()
            .unwrap()
            .join("multi-part-properties-test");
        std::fs::create_dir_all(&store).unwrap();
        app.source.store = store.clone();
        app.text = true;
        let run = |args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .arg("--store")
                .arg(&store)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            crate::tools::decode(&output.stdout).unwrap()
        };
        let profile = |width| {
            let reply = run(&["define-profile", "--width", width, "--height", "200"]);
            crate::tools::text(reply.get("definition").unwrap(), "digest").unwrap()
        };
        let from = profile("100");
        let beam_profile = profile("150");
        let to = profile("250");
        let columns = [
            ("019a7bf0-0000-7000-8000-0000000b0001", 0.0),
            ("019a7bf0-0000-7000-8000-0000000b0002", 4000.0),
            ("019a7bf0-0000-7000-8000-0000000b0003", 8000.0),
        ];
        for (index, (id, x)) in columns.into_iter().enumerate() {
            let (kind, start, end, profile) = if index == 1 {
                (
                    "beam",
                    format!("{x},-1000,1000"),
                    format!("{x},1000,1000"),
                    &beam_profile,
                )
            } else {
                ("column", format!("{x},0,0"), format!("{x},0,3000"), &from)
            };
            run(&[
                "create-member",
                "--kind",
                kind,
                "--start",
                &start,
                "--end",
                &end,
                "--profile-digest",
                profile,
                "--class",
                if index == 1 { "5" } else { "3" },
                "--new-id",
                id,
            ]);
        }
        let details =
            |id| element_details(&crate::command::model_worker().unwrap(), &store, id).unwrap();
        let before = details(columns[0].0).revision;
        app.reload();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let wait = |app: &mut App, busy: fn(&App) -> bool| {
            let until = Instant::now() + Duration::from_secs(20);
            while busy(app) && Instant::now() < until {
                app_frame(app, &ctx, vec![]);
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!busy(app), "the UI operation did not finish");
        };
        wait(&mut app, |app| {
            app.loaded.is_none() || app.reload_job.is_some()
        });
        let pick_ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, 600.0));
        let plane = beamcraft_engine::work_plane::WorkPlane::new(
            [4000.0, 0.0, 3000.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )
        .unwrap();
        let origin = app.view_origin();
        let view = crate::camera::Camera::aligned_to(plane, origin, 8000.0, 12000.0)
            .unwrap()
            .view(body.width() / body.height())
            .unwrap();
        let key = app.views.active_pane().unwrap().key;
        let viewport_frame = |app: &mut App, events| {
            pick_ctx
                .run_ui(
                    egui::RawInput {
                        screen_rect: Some(body),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let response = ui.interact(
                            body,
                            egui::Id::unique("column-selection-test"),
                            super::viewport_sense(),
                        );
                        app.pane_input(
                            ui,
                            &super::work_area::PaneDraw {
                                key,
                                response,
                                view,
                            },
                        );
                    },
                )
                .drop_without_applying_deltas();
        };
        let pick = |app: &mut App, x, modifiers| {
            let local = [
                (x - origin[0]) as f32,
                -origin[1] as f32,
                (3000.0 - origin[2]) as f32,
            ];
            let [u, v, _] = view.project(local);
            let pos = egui::pos2(
                (1.0 + u) * body.width() / 2.0,
                (1.0 - v) * body.height() / 2.0,
            );
            viewport_frame(
                app,
                vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::PointerMoved(pos),
                ],
            );
            for pressed in [true, false] {
                viewport_frame(
                    app,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers,
                    }],
                );
            }
        };
        pick(&mut app, columns[0].1, egui::Modifiers::NONE);
        pick(&mut app, columns[1].1, egui::Modifiers::CTRL);
        wait(&mut app, |app| {
            app.select_job.is_some()
                || !app.pending_selection_clicks.is_empty()
                || app
                    .part_properties
                    .as_ref()
                    .is_none_or(|read| read.loaded.is_none())
        });
        assert_eq!(app.selection_ids(), [columns[0].0, columns[1].0]);

        let bulk = app
            .part_properties
            .as_mut()
            .unwrap()
            .loaded
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap();
        assert_eq!(
            bulk.form.profile.as_deref(),
            Some(crate::props::MIXED_VALUE)
        );
        assert!(bulk.form.class.is_empty());
        bulk.form.class = "7".into();
        bulk.form.plane_offset = "25".into();
        app.open_profile_catalog(super::profile_catalog::ProfileTarget::PartSelection);
        app.apply_profile_selection(to.clone());
        app.profile_catalog.open = false;
        let labels = app_frame(&mut app, &ctx, vec![]);
        assert!(labels.iter().any(|(label, _)| label == "2 parts selected"));
        for field in [
            "Name",
            "Class",
            "Material",
            "Profile",
            "Rotation, °",
            "On plane offset, mm",
            "Level",
            "Z, mm",
        ] {
            assert!(
                labels.iter().any(|(label, _)| label == field),
                "missing {field}"
            );
        }
        assert!(!labels.iter().any(|(label, _)| label == "Thickness, mm"));
        let (_, apply) = labels.iter().find(|(label, _)| label == "Apply").unwrap();
        app_frame(&mut app, &ctx, click(*apply));
        wait(&mut app, |app| app.props_job.is_some());
        assert_eq!(
            app.props_note,
            Some(Ok("Properties updated on 2 elements.".into()))
        );
        assert_eq!(details(columns[0].0).revision.sequence, before.sequence + 1);
        for (id, _) in columns.iter().take(2) {
            let changed = details(id);
            assert_eq!(changed.profile.as_deref(), Some(to.as_str()));
            assert_eq!(changed.class, 7);
            assert_eq!(changed.section_placement.unwrap().plane_offset_mm, 25.0);
        }
        assert_eq!(
            details(columns[2].0).profile.as_deref(),
            Some(from.as_str())
        );
        run(&["undo-revision"]);
        assert_eq!(
            details(columns[0].0).profile.as_deref(),
            Some(from.as_str())
        );
        assert_eq!(
            details(columns[1].0).profile.as_deref(),
            Some(beam_profile.as_str())
        );
    }

    #[test]
    fn the_levels_list_closes_on_esc_and_on_a_picked_element() {
        use super::workbench::Bench;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        app.text = true;
        app.set_bench(Bench::Levels);
        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, escape());
        assert!(app.bench == Bench::Select, "Esc leaves the levels list");
        // A clicked list row keeps the keyboard focus; Esc still leaves.
        app.tools.definitions.levels = vec![crate::tools::LevelChoice {
            id: "01990000-0000-7000-8000-000000000c02".into(),
            name: "Level 1".into(),
            elevation_mm: 3000.0,
            elements: 0,
        }];
        app.set_bench(Bench::Levels);
        let labels = app_frame(&mut app, &ctx, vec![]);
        let row = labels
            .iter()
            .find(|(l, _)| l.starts_with("Level 1"))
            .unwrap()
            .1;
        app_frame(&mut app, &ctx, click(row));
        assert!(
            app.level_panel
                .selected_ids()
                .contains("01990000-0000-7000-8000-000000000c02")
        );
        app_frame(&mut app, &ctx, escape());
        assert!(
            app.bench == Bench::Select,
            "Esc leaves it from a clicked row"
        );
        // From a text field: the first Esc leaves the field, the next one the list.
        app.set_bench(Bench::Levels);
        let labels = app_frame(&mut app, &ctx, vec![]);
        let row = labels
            .iter()
            .find(|(l, _)| l.starts_with("Level 1"))
            .unwrap()
            .1;
        app_frame(&mut app, &ctx, click(row));
        let labels = app_frame(&mut app, &ctx, vec![]);
        let field = labels.iter().find(|(l, _)| l == "3000").unwrap().1;
        app_frame(&mut app, &ctx, click(field));
        app_frame(&mut app, &ctx, vec![]);
        assert!(ctx.text_edit_focused(), "the elevation field has the focus");
        app_frame(&mut app, &ctx, escape());
        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, escape());
        assert!(
            app.bench == Bench::Select,
            "Esc leaves it from a text field"
        );

        // A click on a column shows the column's properties, not the levels.
        app.set_bench(Bench::Levels);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(Some(crate::command::Selected {
            id: "01990000-0000-7000-8000-000000000c01".into(),
            info: Err(ToolError::local("NOT_FOUND", "no store in this test")),
            details: Err(ToolError::local("NOT_FOUND", "no store in this test")),
        })))
        .unwrap();
        app.begin_select(rx);
        app.poll_select();
        assert!(app.bench == Bench::Select, "a picked element leaves it");

        // A click on empty space shows the view's properties instead of the levels.
        app.set_bench(Bench::Levels);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(None)).unwrap();
        app.begin_select(rx);
        app.poll_select();
        assert!(app.bench == Bench::View, "an empty click shows the view");
    }

    #[test]
    fn a_window_test_starts_with_no_startup_refresh_in_flight() {
        // A window test injects its own choices; the refresh `App::open` starts must not clear
        // them from a frame of the test (issue 907).
        let Some(app) = headless() else { return };
        assert!(app.reload_job.is_none(), "the store window");
        let Some(source) = headless_source() else {
            return;
        };
        assert!(source.reload_job.is_none(), "the source window");
    }

    #[test]
    fn menu_sub_pages_go_back_to_their_section_and_escape_walks_up() {
        use super::workbench::MenuSection;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        app.text = true;
        app.menu_open = true;
        for (section, entry, sub_page) in [
            (MenuSection::Help, "About BeamCraft", MenuSection::About),
            (
                MenuSection::Catalogs,
                "Profile catalog",
                MenuSection::Profiles,
            ),
        ] {
            app.menu_section = section;
            // The first frame lays the page out; the click lands on the second.
            let labels = app_frame(&mut app, &ctx, vec![]);
            let pos = labels.iter().find(|(l, _)| l == entry).unwrap().1;
            app_frame(&mut app, &ctx, click(pos));
            assert_eq!(app.menu_section, sub_page);
            let labels = app_frame(&mut app, &ctx, vec![]);
            let back = labels.iter().find(|(l, _)| l == "‹ Back").unwrap().1;
            // Back button.
            app_frame(&mut app, &ctx, click(back));
            assert_eq!(app.menu_section, section);
            assert!(app.menu_open);
            // Esc walks up one level at a time.
            app.menu_section = sub_page;
            app_frame(&mut app, &ctx, escape());
            assert_eq!(app.menu_section, section);
            assert!(app.menu_open);
            app_frame(&mut app, &ctx, escape());
            assert!(!app.menu_open);
            app.menu_open = true;
        }
    }

    #[test]
    fn command_search_escape_preserves_the_selected_member() {
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        app.text = true;
        let id = "019a7bf0-0000-7000-8000-000000946102";
        app.editor.select(crate::edit::ElementInfo {
            id: id.into(),
            kind: "beam".into(),
            name: "Beam".into(),
            translation_mm: [0.0; 3],
            contour: None,
        });
        app.command_search = true;
        app.command_focus = true;
        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, vec![egui::Event::Text("component".into())]);
        app_frame(&mut app, &ctx, escape());
        assert!(!app.command_search);
        assert_eq!(app.editor.selected().map(|s| s.id.as_str()), Some(id));

        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, escape());
        assert!(app.editor.selected().is_none());
    }

    #[test]
    fn command_search_over_the_menu_takes_escape_first() {
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        app.text = true;
        app.menu_open = true;
        app.command_search = true;
        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, escape());
        assert!(!app.command_search);
        assert!(app.menu_open);
    }

    #[test]
    fn open_model_folder_reports_a_missing_store_in_the_menu() {
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        // A store that cannot exist, so no file manager is ever launched by the test.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        app.source.store = std::env::temp_dir().join(format!(
            "bc-open-folder-missing-{}-{nanos}",
            std::process::id()
        ));
        assert!(!app.source.store.exists());
        app.text = true;
        app.menu_open = true;
        let labels = app_frame(&mut app, &ctx, vec![]);
        let pos = labels
            .iter()
            .find(|(l, _)| l == "Open model folder")
            .unwrap()
            .1;
        app_frame(&mut app, &ctx, click(pos));
        let Some(Err(error)) = app.menu_note.clone() else {
            panic!("expected an error note, got {:?}", app.menu_note);
        };
        assert!(error.contains("no longer exists"), "{error}");
        let labels = app_frame(&mut app, &ctx, vec![]);
        assert!(labels.iter().any(|(l, _)| *l == error));
        // The note belongs to the page: leaving the menu clears it.
        app.close_menu();
        assert_eq!(app.menu_note, None);
    }

    #[test]
    fn release_frees_the_viewport_and_view_window_textures() {
        let Some(mut app) = headless() else { return };
        let texture = app.texture_id().unwrap();
        app.open_pane(None);
        assert_eq!(app.views.panes.len(), 2);
        for pane in &mut app.views.panes {
            pane.target
                .resize(&app.state, 64, 64, None, &app.stats)
                .unwrap();
        }
        let textures: Vec<egui::TextureId> = app
            .views
            .panes
            .iter()
            .map(|p| p.target.texture().unwrap())
            .collect();
        assert!(textures.contains(&texture));
        {
            let renderer = app.state.renderer.read();
            assert!(textures.iter().all(|t| renderer.texture(t).is_some()));
        }
        app.release();
        {
            let renderer = app.state.renderer.read();
            assert!(textures.iter().all(|t| renderer.texture(t).is_none()));
        }
        // A second release finds nothing left to free.
        app.release();
        assert!(app.state.renderer.read().texture(&texture).is_none());
    }

    #[test]
    fn the_main_viewport_is_the_only_pane() {
        let Some(mut app) = headless() else { return };
        assert_eq!(app.views.panes.len(), 1);
        let pane = app.views.active_pane().unwrap();
        assert_eq!(pane.view, app.default_view_id());
        assert!(
            pane.view.is_some(),
            "the main viewport shows the default view"
        );
        assert_eq!(pane.title, "3D View");
        assert_eq!(pane.mode, RenderMode::Shaded);
        assert!(pane.grids);
        assert_eq!(pane.target.size(), Some([1280, 800]));
        let texture = app.texture_id().unwrap();
        assert!(app.state.renderer.read().texture(&texture).is_some());
        app.release();
        assert!(app.state.renderer.read().texture(&texture).is_none());
        assert_eq!(app.texture_id(), None);
        // A second release is harmless.
        app.release();
        assert!(app.state.renderer.read().texture(&texture).is_none());
    }

    #[test]
    fn an_open_request_keeps_the_window_identity() {
        let Some(mut app) = headless() else { return };
        app.source.workspace = Some("/w/personal".into());
        app.source.published = Some("/w/published".into());
        app.source.samples = Some(4);
        app.source.actor = Some("actor".into());
        app.source.environment = Some("Default".into());
        app.source.author = Some("Ada".into());
        app.source.config_dir = Some("/c/config".into());
        assert!(app.take_open_request().is_none());
        app.open_request = Some("/m/Model B".into());
        let source = app.take_open_request().unwrap();
        assert_eq!(source.store, std::path::PathBuf::from("/m/Model B"));
        assert_eq!(source.workspace, None);
        assert_eq!(source.published, None);
        assert_eq!(source.samples, Some(4));
        assert_eq!(source.actor.as_deref(), Some("actor"));
        assert_eq!(source.environment.as_deref(), Some("Default"));
        assert_eq!(source.author.as_deref(), Some("Ada"));
        assert_eq!(
            source.config_dir,
            Some(std::path::PathBuf::from("/c/config"))
        );
        // The request is consumed.
        assert_eq!(app.open_request, None);
        assert!(app.take_open_request().is_none());
    }

    #[test]
    fn command_search_takes_keyboard_focus_and_escape_closes_it() {
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        app.command_search = true;
        app.command_focus = true;
        let mut frame = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |_| app.command_dialog(&ctx),
            );
            output.drop_without_applying_deltas();
        };
        frame(vec![]);
        frame(vec![]);
        frame(vec![egui::Event::Text("fit".into())]);
        frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(app.command_query, "fit");
        assert!(!app.command_search);
    }

    /// A refresh that read `scene`.
    fn reloaded(scene: Result<Refreshed, Error>) -> Reloaded {
        Reloaded {
            scene,
            definitions: Err(ToolError::local("NOT_FOUND", "no store in this test")),
            grids: Ok(crate::grid::GridScene::default()),
            foreign: None,
            timing: RefreshTiming::default(),
        }
    }

    /// A refresh whose scene is `plates` synthetic kernel plates.
    pub(super) fn refreshed(plates: u32) -> Reloaded {
        let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
        let snapshot =
            ViewSnapshot::build(pin, plate_scene(plates, false).unwrap(), &Limits::default())
                .unwrap();
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        reloaded(Ok(Refreshed::New(Box::new((snapshot, scene)))))
    }

    /// Hands `reloaded` to the window as the result of the refresh in flight.
    pub(super) fn deliver(app: &mut App, reloaded: Reloaded) {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(reloaded).unwrap();
        app.reload_job = Some(rx);
        app.poll_reload();
    }

    #[test]
    fn interactive_plate_and_member_creation_use_real_commands_without_preview_steps() {
        let mut app =
            headless().expect("a software/native adapter is required for modelling acceptance");
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let root = std::env::temp_dir().join(format!(
            "bc-interactive-{}-{}",
            std::process::id(),
            beamcraft_model::digest::Sha256::digest(
                format!("{:?}", std::time::SystemTime::now()).as_bytes()
            )
            .unwrap()
        ));
        std::fs::create_dir_all(&root).unwrap();
        app.source.store = root.join("model");
        std::fs::create_dir_all(&app.source.store).unwrap();
        app.loaded = None; // The first plate must work in an entirely empty model.
        let ray = |x, y| crate::edit::Ray {
            origin: [x, y, 5000.0],
            direction: [0.0, 0.0, -1.0],
        };
        let run = |store: &std::path::Path, args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .args(["--store", store.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        let wait = |app: &mut App| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while app.job.is_some() && std::time::Instant::now() < deadline {
                app.poll_commit();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.job.is_none(), "creation timed out");
            assert!(app.last_commit_ok, "{:?}", app.tool_note);
        };
        app.set_bench(super::workbench::Bench::Plate);
        app.place_plate(ray(0.0, 0.0));
        app.place_plate(ray(4000.0, 0.0));
        assert!(app.job.is_none());
        app.set_bench(super::workbench::Bench::Select); // Cancelling publishes nothing.
        assert!(!app.source.store.join("revisions").exists());
        assert!(app.plate_draft.points().is_empty());
        app.set_bench(super::workbench::Bench::Plate);
        for [x, y] in [[0.0, 0.0], [4000.0, 0.0], [4000.0, 3000.0], [0.0, 3000.0]] {
            app.place_plate(ray(x, y));
        }
        assert!(app.job.is_none());
        app.finish_plate();
        assert!(app.job.is_some());
        wait(&mut app);
        let inspected = run(&app.source.store, &["inspect-elements"]);
        assert_eq!(inspected.get("plates").unwrap().array().unwrap().len(), 1);
        assert!(app.plate_draft.points().is_empty());
        let profile = run(
            &app.source.store,
            &["define-profile", "--width", "100", "--height", "200"],
        );
        app.tools.member.profile = Some(
            profile
                .get("definition")
                .unwrap()
                .get("digest")
                .unwrap()
                .string()
                .unwrap()
                .into(),
        );
        app.set_bench(super::workbench::Bench::Beam);
        app.place_beam(ray(10000.0, 10000.0));
        assert!(app.job.is_none());
        app.place_beam(ray(15000.0, 10000.0));
        assert!(
            app.job.is_some(),
            "second point must create without Preview/Commit"
        );
        wait(&mut app);
        let inspected = run(&app.source.store, &["inspect-elements"]);
        assert_eq!(inspected.get("members").unwrap().array().unwrap().len(), 1);
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                app.tools_panel(ui);
            },
        );
        let labels = output
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(t) = &shape.shape {
                    Some(t.galley.text().to_owned())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert!(!labels.iter().any(|text| text.contains("create-member")
            || text.contains("--store")
            || text == "Commit"
            || text == "Preview"));
        output.drop_without_applying_deltas();
        let member_id = inspected.get("members").unwrap().array().unwrap()[0]
            .get("element_id")
            .unwrap()
            .string()
            .unwrap();
        let worker = super::command::model_worker().unwrap();
        let mut details =
            crate::command::element_details(&worker, &app.source.store, member_id).unwrap();
        details.quantities.stored_volume_freshness = Some("stale".into());
        let stamp = details.revision.clone();
        app.props.load(member_id, Ok(details));
        app.props.observe_head(Some(stamp));
        app.set_bench(super::workbench::Bench::Select);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1100.0),
                )),
                ..Default::default()
            },
            |ui| {
                app.props_panel(ui);
                app.property_actions(ui);
            },
        );
        let labels = output
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(t) = &shape.shape {
                    Some(t.galley.text().to_owned())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        for expected in ["Apply", "Reset", "Level", "Not available"] {
            assert!(
                labels.iter().any(|label| label == expected),
                "missing {expected}: {labels:?}"
            );
        }
        assert!(
            labels
                .iter()
                .any(|text| text.contains("stored value out of date"))
        );
        assert!(!labels.iter().any(|text| text.contains("Command preview")
            || text.contains("Preview command")
            || text.contains("Revision and quantities")
            || text.contains(member_id)
            || text.contains("--")));
        output.drop_without_applying_deltas();
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_undo_that_keeps_the_extents_keeps_the_zoomed_camera() {
        // Issue 562 item 50: undo and redo reset a zoomed-in camera to the whole-model fit
        // although the framing did not change; a Move keeps it. The workspace edit sits inside
        // the model's bounds, so the extents agree before and after the undo.
        let Some(mut app) = headless() else { return };
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("bc-undo-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("model");
        let run = |args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
        };
        run(&[
            "create-project",
            "--parent",
            root.to_str().unwrap(),
            "--name",
            "model",
        ]);
        run(&[
            "define-profile",
            "--store",
            store.to_str().unwrap(),
            "--family",
            "i_shape",
            "--h",
            "300",
            "--b",
            "150",
            "--tw",
            "8",
            "--tf",
            "12",
            "--r",
            "12",
            "--designation",
            "I300",
        ]);
        for (name, start, end, kind) in [
            ("B1", "0,0,0", "12000,0,0", "beam"),
            ("B2", "0,6000,0", "12000,6000,0", "beam"),
            ("C1", "12000,0,0", "12000,6000,0", "column"),
        ] {
            run(&[
                "create-member",
                "--store",
                store.to_str().unwrap(),
                "--start",
                start,
                "--end",
                end,
                "--profile",
                "I300",
                "--kind",
                kind,
                "--name",
                name,
            ]);
        }
        let workspace = root.join("workspace");
        run(&[
            "create-workspace",
            "--store",
            store.to_str().unwrap(),
            "--workspace-dir",
            workspace.to_str().unwrap(),
        ]);
        // The edit the undo takes back: a plate far outside the model's bounds, so the undo
        // really shrinks the framing.
        run(&[
            "create-plate",
            "--store",
            workspace.to_str().unwrap(),
            "--width",
            "1200",
            "--length",
            "800",
            "--thickness",
            "12",
            "--name",
            "P1",
            "--translation",
            "1500,2000,0",
            "--new-id",
            "019a0000-0000-7000-8000-000000005001",
        ]);
        // A second element outside the beams' box, so its undo changes the extents.
        run(&[
            "create-plate",
            "--store",
            workspace.to_str().unwrap(),
            "--width",
            "500",
            "--length",
            "500",
            "--thickness",
            "10",
            "--name",
            "P9",
            "--translation",
            "20000,20000,0",
            "--new-id",
            "019a0000-0000-7000-8000-000000005009",
        ]);
        app.source.store = workspace.clone();
        app.source.workspace = Some(workspace.clone());
        let snapshot = Arc::new(crate::source::load_with_grids(&workspace).unwrap().0);
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        // The delivery's own framing, then a zoom in.
        let refresh = |app: &mut App| {
            app.reload();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.reload_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_reload();
                app.poll_colour();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.reload_job.is_none(), "the refresh timed out");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.colour_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_colour();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        refresh(&mut app);
        let (before_target, before_extent, before_aspect) = {
            let summary = app.loaded.as_ref().unwrap().summary;
            let (target, extent) = app.grid_framing(&summary);
            let aspect = app.aspect();
            let pane = app.views.active_pane_mut().unwrap();
            pane.camera.fit(target, extent, aspect).unwrap();
            pane.framed = Some((target, extent, aspect));
            (target, extent, aspect)
        };
        app.views
            .active_pane_mut()
            .unwrap()
            .camera
            .navigate([0.0, 0.0], [0.0; 2], 3.0)
            .unwrap();
        let zoomed = app.views.active_pane().unwrap().camera;
        assert_ne!(
            zoomed.distance(),
            10.0,
            "the zoom must be visible in the distance"
        );
        // Undo the outside plate the way the window runs it (Ctrl+Z): the framing shrinks (the
        // extents change), and undo is view state, not model state — the camera must stay
        // where the user left it (issue 562 item 50).
        app.start_edit(Some(crate::edit::EditKind::Undo));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.edit_job.is_some() && std::time::Instant::now() < deadline {
            app.poll_edit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.edit_job.is_none(), "the undo timed out");
        refresh(&mut app);
        assert!(app.loaded.is_some(), "the undo must not empty the view");
        {
            let summary = app.loaded.as_ref().unwrap().summary;
            let (target, extent) = app.grid_framing(&summary);
            assert_ne!(
                (target, extent),
                (before_target, before_extent),
                "the test must shrink the framing for the undo to matter"
            );
            let pane = app.views.active_pane().unwrap();
            assert_eq!(
                pane.framed,
                Some((target, extent, before_aspect)),
                "the tracked framing follows the scene without moving the camera"
            );
        }
        // Redo brings the plate back: the camera still stays.
        app.start_edit(Some(crate::edit::EditKind::Redo));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.edit_job.is_some() && std::time::Instant::now() < deadline {
            app.poll_edit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.edit_job.is_none(), "the redo timed out");
        refresh(&mut app);
        let pane = app.views.active_pane().unwrap();
        assert_eq!(
            pane.framed,
            Some((before_target, before_extent, before_aspect))
        );
        assert!(
            (pane.camera.distance() - zoomed.distance()).abs() < 1e-3,
            "undo/redo reset the zoom: {:?} -> {:?}",
            zoomed.distance(),
            pane.camera.distance()
        );
        let before_view = zoomed.view(1.0).unwrap().project([0.0; 3]);
        let after_view = pane.camera.view(1.0).unwrap().project([0.0; 3]);
        assert!(
            (before_view[0] - after_view[0]).abs() < 1e-3
                && (before_view[1] - after_view[1]).abs() < 1e-3,
            "the target moved: {before_view:?} -> {after_view:?}"
        );
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_hidden_category_does_not_pull_the_camera_into_the_rest() {
        // Issue 562 item 19: hiding a category filters the drawn scene, and the next refresh
        // framed that remainder — the camera landed inside the model with two grid lines and a
        // hugely magnified element. The framing is the model's own; a hide is display state.
        let Some(mut app) = headless() else { return };
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("bc-hide-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("model");
        let run = |args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
        };
        run(&[
            "create-project",
            "--parent",
            root.to_str().unwrap(),
            "--name",
            "model",
        ]);
        // One beam and one plate far outside it: hiding the plates must not reframe onto the
        // beam.
        run(&[
            "create-plate",
            "--store",
            store.to_str().unwrap(),
            "--width",
            "1200",
            "--length",
            "800",
            "--thickness",
            "12",
            "--name",
            "Near",
            "--translation",
            "1500,2000,0",
        ]);
        run(&[
            "create-plate",
            "--store",
            store.to_str().unwrap(),
            "--width",
            "500",
            "--length",
            "500",
            "--thickness",
            "10",
            "--name",
            "Far",
            "--translation",
            "20000,20000,0",
        ]);
        app.source.store = store.clone();
        let snapshot = Arc::new(crate::source::load_store(&store).unwrap());
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        let refresh = |app: &mut App| {
            app.reload();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.reload_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_reload();
                app.poll_colour();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.reload_job.is_none(), "the refresh timed out");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.colour_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_colour();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        refresh(&mut app);
        let (target, extent, aspect) = {
            let summary = app.loaded.as_ref().unwrap().full;
            let (target, extent) = app.grid_framing(&summary);
            let aspect = app.aspect();
            let pane = app.views.active_pane_mut().unwrap();
            pane.camera.fit(target, extent, aspect).unwrap();
            pane.framed = Some((target, extent, aspect));
            (target, extent, aspect)
        };
        let fitted = app.views.active_pane().unwrap().camera;
        // The hide filters the drawn scene: its summary covers the near plate only, while the
        // model's framing keeps both plates.
        let mut shrunk = app.loaded.as_ref().unwrap().summary;
        shrunk.max = [
            shrunk.max[0].min(2500.0),
            shrunk.max[1].min(3000.0),
            shrunk.max[2],
        ];
        app.loaded.as_mut().unwrap().summary = shrunk;
        // An unchanged refresh (the same head again, as the `R` key reads it).
        refresh(&mut app);
        assert!(app.loaded.is_some());
        let pane = app.views.active_pane().unwrap();
        assert!(
            (pane.camera.distance() - fitted.distance()).abs() < 1e-3,
            "the hide pulled the camera onto the rest: {:?} -> {:?}",
            fitted.distance(),
            pane.camera.distance()
        );
        assert_eq!(pane.framed, Some((target, extent, aspect)));
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_catalogue_default_colours_the_first_delivery_without_a_job() {
        // Issue 562 item 34: the model opened grey for seconds (and in every --window-shot)
        // because the automatic catalogue set waited for a CLI evaluation. The set is the
        // snapshot's own kinds, so the first delivery colours at once.
        let Some(mut app) = headless() else { return };
        let pin = ViewPin::new(Sha256::digest(b"revision").unwrap(), 1);
        let snapshot = Arc::new(
            ViewSnapshot::build(pin, plate_scene(3, false).unwrap(), &Limits::default()).unwrap(),
        );
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        assert!(app.colour.is_none() && app.colour_job.is_none());
        app.start_colour(crate::colour_sets::CATALOGUE_SET_NAME, true);
        assert!(
            app.colour_job.is_none(),
            "no evaluation may wait behind the default"
        );
        let (name, overlay) = app.colour.as_ref().expect("the default applied");
        assert_eq!(name, crate::colour_sets::CATALOGUE_SET_NAME);
        assert_eq!(overlay.len(), snapshot.elements().len());
        // The tint the CLI evaluation answers with, straight from the set's own rules.
        let plate_tint =
            crate::colour_sets::Set::tint(&crate::colour_sets::catalogue_set().rules[1]);
        for entry in snapshot.elements() {
            assert_eq!(overlay.tint_of(entry.id), plate_tint, "{:?}", entry.id);
        }
        assert!(app.colour_touched);
    }

    #[test]
    fn a_refresh_colours_elements_another_process_added() {
        // Issue 562 item 20: a plate added while the window was open stayed grey beside its
        // coloured siblings; R did not help. Every delivery of the catalogue set re-derives
        // the overlay from the snapshot's kinds.
        let Some(mut app) = headless() else { return };
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("bc-live-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("model");
        let run = |args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        run(&[
            "create-project",
            "--parent",
            root.to_str().unwrap(),
            "--name",
            "model",
        ]);
        app.source.store = store.clone();
        // A user colour-sets file of their own would suppress the automatic default by
        // design; the test's config directory is empty.
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        app.source.config_dir = Some(config.clone());
        app.colour_sets = crate::colour_sets::Sets::load(Some(&config)).0;
        let refresh = |app: &mut App| {
            app.reload();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.reload_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_reload();
                app.poll_colour();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.reload_job.is_none(), "the refresh timed out");
        };
        refresh(&mut app);
        assert!(app.colour.is_none());
        assert!(
            !app.colour_touched,
            "an empty model cannot consume the default colour choice"
        );
        let first = run(&[
            "create-plate",
            "--store",
            store.to_str().unwrap(),
            "--width",
            "1200",
            "--length",
            "800",
            "--thickness",
            "12",
            "--name",
            "P1",
            "--translation",
            "1500,2000,0",
        ]);
        refresh(&mut app);
        {
            let (name, overlay) = app.colour.as_ref().expect("the default rode the delivery");
            assert_eq!(name, crate::colour_sets::CLASS_SET_NAME);
            assert_eq!(overlay.len(), 1, "{:?}", app.colour_note);
        }
        // Another process adds a plate with class 2 while the window shows the model.
        let second = run(&[
            "create-plate",
            "--store",
            store.to_str().unwrap(),
            "--width",
            "500",
            "--length",
            "500",
            "--thickness",
            "10",
            "--name",
            "P2",
            "--class",
            "2",
            "--translation",
            "6000,2000,0",
        ]);
        refresh(&mut app);
        let (_, overlay) = app.colour.as_ref().expect("still coloured by class");
        assert_eq!(overlay.len(), 2, "the added plate must colour too");
        let added = second
            .get("plate")
            .ok()
            .and_then(|p| p.get("element_id").ok())
            .and_then(|j| j.string().ok())
            .and_then(|s| beamcraft_model::id::ElementId::parse(s).ok())
            .expect("the added plate's id");
        let class_tint = |class: i32| {
            let [r, g, b] = crate::colour_sets::class_rgb(class);
            [
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
                1.0,
            ]
        };
        assert_eq!(overlay.tint_of(added), class_tint(2));

        // Changing the element's class (e.g. from Properties) immediately changes its viewport
        // colour on refresh, matching the USD class palette.
        run(&[
            "update-element",
            "--store",
            store.to_str().unwrap(),
            "--id",
            &added.to_string(),
            "--class",
            "6",
        ]);
        refresh(&mut app);
        let (_, updated_overlay) = app.colour.as_ref().expect("still coloured by class");
        assert_eq!(updated_overlay.tint_of(added), class_tint(6));

        // Explicit Catalogue mode still overrides with kind colours cleanly.
        app.apply_colour(crate::colour_sets::CATALOGUE_SET_NAME);
        let plate_tint =
            crate::colour_sets::Set::tint(&crate::colour_sets::catalogue_set().rules[1]);
        assert_eq!(app.colour.as_ref().unwrap().1.tint_of(added), plate_tint);
        let _ = first;
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_grid_read_keeps_the_guides_the_window_shows() {
        // Issue 562 review: the unchanged-snapshot path must not wipe the guides (or reframe
        // onto the shrunken framing) when one grids read fails; the error reports alone.
        let Some(mut app) = headless() else { return };
        app.grid_scene.lines = vec![crate::grid::GridLine {
            label: "1".into(),
            points: [[0.0, 0.0, 0.0], [0.0, 10_000.0, 0.0]],
        }];
        app.apply_grids(Err(ToolError::local(
            "UNREADABLE_REPLY",
            "the grids could not be read",
        )));
        assert_eq!(app.grid_scene.lines.len(), 1, "the guides stay");
        assert!(matches!(app.grid_note, Some(Err(_))), "{:?}", app.grid_note);
    }

    #[test]
    fn the_weld_tool_makes_and_edits_the_welds_the_commands_make() {
        let mut app =
            headless().expect("a native/software adapter is required for modelling acceptance");
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("bc-weld-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("model");
        let hand = root.join("hand");
        for folder in [&store, &hand] {
            std::fs::create_dir_all(folder).unwrap();
        }
        app.source.store = store.clone();
        // The plates the weld connects, made by hand in both stores so the tool's result and
        // the CLI's must agree.
        let run = |store: &std::path::Path, args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .args(["--store", store.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        // A base plate and a rib standing across its middle, with the same identities in both.
        let a = "019a7bf0-0000-7000-8000-0000008430a1";
        let b = "019a7bf0-0000-7000-8000-0000008430b1";
        for folder in [&store, &hand] {
            for (id, width, thickness, at) in
                [(a, "1000", "10", "0,0,0"), (b, "10", "200", "495,0,10")]
            {
                run(
                    folder,
                    &[
                        "create-plate",
                        "--name",
                        "P",
                        "--new-id",
                        id,
                        "--width",
                        width,
                        "--length",
                        "500",
                        "--thickness",
                        thickness,
                        "--translation",
                        at,
                    ],
                );
            }
        }
        // The window shows the accepted revision, as a reload delivers it.
        let snapshot = Arc::new(crate::source::load_store(&store).unwrap());
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.header(ui);
                    app.ribbon(ui);
                    app.status_bar(ui);
                    app.inspector(ui);
                    app.project_browser(ui);
                    egui::CentralPanel::default().show(ui, |_| {});
                },
            );
            let labels: Vec<(String, egui::Pos2)> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        Some((
                            text.galley.text().to_owned(),
                            text.pos + text.galley.size() / 2.0,
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            output.drop_without_applying_deltas();
            labels
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        // The ribbon's Weld button opens the bench, as a user's click does.
        let weld_button = frame(&mut app, vec![])
            .iter()
            .find(|(text, _)| text == "Weld")
            .map(|(_, pos)| *pos)
            .expect("the ribbon shows the Weld button");
        frame(&mut app, click(weld_button));
        assert_eq!(app.bench, super::workbench::Bench::Weld);
        let ray = |x| crate::edit::Ray {
            origin: [x, 250.0, 5000.0],
            direction: [0.0, 0.0, -1.0],
        };
        // Polls as the window does until the command, the reload and the listing are done.
        let settle = |app: &mut App| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                app.poll_weld();
                app.poll_reload();
                app.poll_select();
                if !app.weld.busy()
                    && app.job.is_none()
                    && app.select_job.is_none()
                    && app.welds_current()
                {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "the window timed out");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let welds = |store: &std::path::Path| {
            let reply = run(store, &["welds"]);
            reply.get("welds").and_then(|j| j.array()).unwrap().to_vec()
        };
        // Everything but the identity, which every weld draws anew.
        let same = |ours: &beamcraft_json::Json, theirs: &beamcraft_json::Json| {
            for key in [
                "name",
                "main",
                "secondary",
                "type",
                "size_mm",
                "penetration",
                "groove",
                "depths_mm",
                "location",
                "side",
                "path_source",
                "runs_mm",
                "all_around",
                "contour",
                "length_mm",
                "volume_mm3",
            ] {
                let (ours, theirs) = (ours.get(key).unwrap(), theirs.get(key).unwrap());
                assert_eq!(ours, theirs, "{key}");
            }
        };

        // Two clicks make a weld along every line where the parts meet.
        app.weld_click(ray(100.0));
        assert_eq!(app.weld.main.as_deref(), Some(a));
        app.weld_click(ray(500.0));
        assert!(app.weld.busy(), "the second part starts the command");
        settle(&mut app);
        assert!(matches!(app.weld.note, Some(Ok(_))), "{:?}", app.weld.note);
        assert!(app.weld.main.is_none() && app.weld.secondary.is_none());
        let common = [
            "create-weld",
            "--name",
            "Weld",
            "--main",
            a,
            "--secondary",
            b,
            "--size",
            "6",
            "--location",
            "workshop",
        ];
        run(
            &hand,
            &[
                &common[..],
                &["--side", "both", "--path", "contact"],
                &["--all-around", "true"],
            ]
            .concat(),
        );
        let made = welds(&store);
        assert_eq!(made.len(), 1);
        same(&made[0], &welds(&hand)[0]);

        // Tab reaches a part under another one in the tool as well: here the base under the rib.
        app.cycle_pick(egui::Pos2::ZERO, ray(500.0), false);
        assert!(app.cycle_label().unwrap().starts_with("2/2  Plate"));
        app.offer_to_tool(egui::Pos2::ZERO);
        app.weld_click(ray(500.0));
        app.tool_offer = None;
        assert_eq!(app.weld.main.as_deref(), Some(a));
        app.weld.clear_placement();

        // The same two parts again make no second weld on the first one.
        app.weld_click(ray(100.0));
        app.weld_click(ray(500.0));
        settle(&mut app);
        assert!(
            matches!(&app.weld.note, Some(Err(m)) if m.contains("already welded along this line")),
            "{:?}",
            app.weld.note
        );
        assert_eq!(welds(&store).len(), 1);
        app.weld.clear_placement();

        // The engine's refusal reaches the status bar and publishes nothing.
        app.weld.form.size = "0".into();
        app.weld_click(ray(100.0));
        app.weld_click(ray(500.0));
        settle(&mut app);
        assert!(
            matches!(&app.weld.note, Some(Err(m)) if m.contains("must be greater than 0")),
            "{:?}",
            app.weld.note
        );
        assert_eq!(welds(&store).len(), 1);

        // A click on the drawn weld selects it, and Apply edits its type and size at once.
        app.set_bench(super::workbench::Bench::Select);
        // With Select welds off a click and Tab reach the plate under the weld; the switches of
        // bolts and assemblies do not hold a weld back.
        use beamcraft_engine::query::pick::SelectionClass;
        app.selection.set(SelectionClass::Welds, false);
        app.start_select_with_modifier(ray(508.0), false);
        settle(&mut app);
        assert_eq!(app.editor.selected().unwrap().id, a);
        app.cycle_pick(egui::Pos2::ZERO, ray(508.0), false);
        assert_eq!(app.pick_cycle.take().unwrap().candidates.len(), 1);
        app.selection.set(SelectionClass::Welds, true);
        // With it on Tab names each thing under the pointer in turn, and Shift+Tab steps back.
        let mut offered = |back| {
            app.cycle_pick(egui::Pos2::ZERO, ray(508.0), back);
            app.cycle_label().unwrap()
        };
        assert!(offered(false).starts_with("2/2  Plate"));
        assert_eq!(offered(false), "1/2  weld Weld, 6 mm, z 10");
        assert!(offered(true).starts_with("2/2  Plate"));
        app.pick_cycle = None;
        app.selection.set(SelectionClass::Bolts, false);
        app.selection.set(SelectionClass::Assemblies, false);
        app.start_select_with_modifier(ray(508.0), false);
        settle(&mut app);
        app.selection.set(SelectionClass::Bolts, true);
        app.selection.set(SelectionClass::Assemblies, true);
        let id = app.editor.selected().unwrap().id.clone();
        assert_eq!(app.editor.selected().unwrap().kind, "weld");
        assert_eq!(made[0].get("id").and_then(|j| j.string()).unwrap(), id);
        frame(&mut app, vec![]);
        let form = &mut app.weld.edit.as_mut().unwrap().form;
        assert_eq!(form.size, "6");
        form.weld_type = steel::model::command::WeldType::Square;
        form.size = "8".into();
        form.full = false;
        form.gap = "4".into();
        frame(&mut app, vec![]);
        let apply = frame(&mut app, vec![])
            .into_iter()
            .find(|(text, _)| text == "Apply")
            .expect("a changed weld can be applied")
            .1;
        frame(&mut app, click(apply));
        assert!(app.weld.busy(), "Apply starts the edit");
        settle(&mut app);
        let by_hand = welds(&hand)[0]
            .get("id")
            .and_then(|j| j.string())
            .unwrap()
            .to_owned();
        run(
            &hand,
            &[
                "update-weld",
                "--target",
                &by_hand,
                "--type",
                "square",
                "--size",
                "8",
                "--gap",
                "4",
            ],
        );
        let edited = welds(&store);
        same(&edited[0], &welds(&hand)[0]);

        // One Apply is one undo unit.
        run(&store, &["undo-revision"]);
        same(&welds(&store)[0], &made[0]);
        run(&store, &["redo-revision"]);

        // By points: the two parts, then the points of the line until it is ended.
        app.reload();
        app.weld_load();
        settle(&mut app);
        app.weld.use_line(true);
        app.set_bench(super::workbench::Bench::Weld);
        app.weld.form.size = "6".into();
        assert_eq!(app.weld.form.side, steel::model::command::WeldSide::Arrow);
        assert!(!app.weld.form.all_around);
        app.weld_click(ray(100.0));
        app.weld_click(ray(500.0));
        assert!(!app.weld.busy() && app.weld_picking_point());
        app.accept_weld_point([505.0, 100.0, 10.0]).unwrap();
        assert!(app.accept_weld_point([505.0, 100.0, 10.0]).is_err());
        // One point is no line yet: the refusal keeps it.
        assert!(app.finish_weld_line() && !app.weld.busy());
        assert!(matches!(app.weld.note, Some(Err(_))));
        app.accept_weld_point([505.0, 300.0, 10.0]).unwrap();
        app.accept_weld_point([705.0, 300.0, 10.0]).unwrap();
        assert!(!app.weld.busy() && app.weld.points.len() == 3);
        assert!(app.finish_weld_line());
        settle(&mut app);
        assert!(app.weld.points.is_empty() && app.weld.main.is_none());
        assert!(matches!(app.weld.note, Some(Ok(_))), "{:?}", app.weld.note);
        run(
            &hand,
            &[
                &common[..],
                &[
                    "--side",
                    "arrow",
                    "--path",
                    "505,100,10;505,300,10;705,300,10",
                ],
            ]
            .concat(),
        );
        let by_points = |store: &std::path::Path| {
            welds(store)
                .into_iter()
                .find(|weld| {
                    weld.get("path_source").and_then(|j| j.string()).ok() == Some("manual")
                })
                .unwrap()
        };
        same(&by_points(&store), &by_points(&hand));
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_bolt_ribbon_creates_and_previews_a_group_through_the_model_worker() {
        let mut app =
            headless().expect("a native/software adapter is required for modelling acceptance");
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("bc-bolt-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("model");
        let hand = root.join("hand");
        for folder in [&store, &hand] {
            std::fs::create_dir_all(folder).unwrap();
        }
        app.source.store = store.clone();
        // The two stacked plates the group connects, made by hand in both stores so the tool's
        // result and the CLI's must agree.
        let run = |store: &std::path::Path, args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .args(["--store", store.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/libraries/synthetic-fasteners.usda");
        let plate = |store: &std::path::Path, id: &str, z: &str| {
            run(
                store,
                &[
                    "create-plate",
                    "--width",
                    "1000",
                    "--length",
                    "500",
                    "--thickness",
                    "10",
                    "--name",
                    "P",
                    "--new-id",
                    id,
                    "--translation",
                    &format!("0,0,{z}"),
                ],
            );
            let listing = run(store, &["inspect-elements"]);
            listing
                .get("plates")
                .and_then(|j| j.array())
                .unwrap()
                .iter()
                .find(|p| p.get("element_id").ok().and_then(|j| j.string().ok()) == Some(id))
                .and_then(|p| p.get("element_id").ok())
                .and_then(|j| j.string().ok())
                .map(str::to_owned)
                .unwrap_or_else(|| panic!("plate {id} is not listed"))
        };
        let (a, b) = (
            plate(&store, "019a7bf0-0000-7000-8000-00000071b001", "0"),
            plate(&store, "019a7bf0-0000-7000-8000-00000071b002", "10"),
        );
        run(
            &store,
            &[
                "create-grid",
                "--name",
                "Bolt layout",
                "--u-expression",
                "150 250",
                "--v-expression",
                "250",
                "--u-span",
                "0,500",
                "--v-span",
                "0,1000",
            ],
        );
        let (hand_a, hand_b) = (
            plate(&hand, "019a7bf0-0000-7000-8000-00000071b101", "0"),
            plate(&hand, "019a7bf0-0000-7000-8000-00000071b102", "10"),
        );
        // The window shows the accepted revision, as a reload delivers it.
        let snapshot = Arc::new(crate::source::load_store(&store).unwrap());
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.header(ui);
                    app.ribbon(ui);
                    app.status_bar(ui);
                    app.inspector(ui);
                    app.project_browser(ui);
                    app.show_bolt_catalog(ui.ctx());
                    egui::CentralPanel::default().show(ui, |_| {});
                },
            );
            let labels: Vec<(String, egui::Pos2)> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        Some((
                            text.galley.text().to_owned(),
                            text.pos + text.galley.size() / 2.0,
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            output.drop_without_applying_deltas();
            labels
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        // The ribbon's Bolts button opens the bench, as a user's click does.
        let bolts_button = frame(&mut app, vec![])
            .iter()
            .find(|(text, _)| text == "Bolts")
            .map(|(_, pos)| *pos)
            .expect("the ribbon shows the Bolts button");
        frame(&mut app, click(bolts_button));
        assert_eq!(app.bench, super::workbench::Bench::Bolt);
        // The bench's opening groups listing runs on a worker; the picks wait for it, as any
        // click waits for a command.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.bolt.groups_job.is_some() && std::time::Instant::now() < deadline {
            app.poll_bolt();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.bolt.groups_job.is_none(),
            "the groups listing timed out"
        );
        // The project's catalogue lists the built-in default bolts, and the form starts on the
        // first size of the first standard: no library file is named anywhere.
        frame(&mut app, vec![]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.bolt.catalogue_job.is_some() && std::time::Instant::now() < deadline {
            app.poll_bolt();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.bolt.library.is_empty());
        assert_eq!(app.bolt.standard, "ISO 4014");
        assert_eq!(app.bolt.designation, "ISO-M12");
        assert_eq!(app.bolt.sizes().len(), 4);
        // The definition resolves through the project's catalogue with no library file.
        let pinned = {
            let worker = crate::command::model_worker().unwrap();
            let control = crate::command::control_for(Default::default()).unwrap();
            beamcraft_commands::worker::fastener_at(
                &worker,
                beamcraft_commands::worker::LibraryFastener {
                    library: String::new(),
                    designation: "ISO-M16".into(),
                    store: Some(app.source.store.clone()),
                },
                &control,
            )
        };
        assert!(pinned.is_ok(), "{:?}", pinned.err());
        // Browse without changing the form, then explicitly accept the selected definition.
        // The catalogues sit on the Manage tab.
        let tab = app.ribbon_tab;
        app.ribbon_tab = super::workbench::RibbonTab::Manage;
        let catalog_button = frame(&mut app, vec![])
            .into_iter()
            .find(|(text, _)| text == "Bolt catalogue")
            .unwrap()
            .1;
        frame(&mut app, click(catalog_button));
        assert!(app.bolt_catalog.open);
        app.ribbon_tab = tab;
        frame(&mut app, vec![]);
        let row = frame(&mut app, vec![])
            .into_iter()
            .find(|(text, _)| text.ends_with("ISO-M16"))
            .unwrap()
            .1;
        frame(&mut app, click(row));
        assert_eq!(app.bolt.designation, "ISO-M12");
        let select = frame(&mut app, vec![])
            .into_iter()
            .find(|(text, _)| text == "Select bolt")
            .unwrap()
            .1;
        frame(&mut app, click(select));
        assert!(!app.bolt_catalog.open);
        assert_eq!(app.bolt.designation, "ISO-M16");
        assert_eq!(app.bolt.spec, pinned.ok());
        let inspection = beamcraft_commands::view::inspect_store(store.to_str().unwrap()).unwrap();
        app.grid_scene = crate::grid::GridScene::from_guides(
            beamcraft_commands::view::guides(&inspection).unwrap(),
        )
        .unwrap();
        app.set_grids_shown(true);
        app.selection
            .set(beamcraft_engine::query::pick::SelectionClass::Grids, true);
        let origin = app.view_origin();
        let plane = beamcraft_engine::work_plane::WorkPlane::parallel("xy", 0.0).unwrap();
        let camera = crate::camera::Camera::aligned_to(plane, origin, 2000.0, 2000.0).unwrap();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(720.0));
        let pane = app.views.active_pane_mut().unwrap();
        pane.camera = camera;
        pane.body = rect;
        let key = pane.key;
        let view = camera.view(1.0).unwrap();
        let viewport_ctx = egui::Context::default();
        let viewport_frame = |app: &mut App, events| {
            viewport_ctx
                .run_ui(
                    egui::RawInput {
                        screen_rect: Some(rect),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        app.construction_keyboard(ui.ctx());
                        let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                        app.pane_input(
                            ui,
                            &super::work_area::PaneDraw {
                                key,
                                response,
                                view,
                            },
                        );
                    },
                )
                .drop_without_applying_deltas();
        };
        let project = |point| crate::grid::project(point, rect, &view, origin).unwrap();
        viewport_frame(&mut app, vec![]);
        // The picks resolve on the snapshot on screen. The low plate is picked through its side
        // face (the upper plate hides it from above), the high one through its top.
        let ray = |x, y| crate::edit::Ray {
            origin: [x, y, 5000.0],
            direction: [0.0, 0.0, -1.0],
        };
        let side = crate::edit::Ray {
            origin: [-500.0, 250.0, 5.0],
            direction: [1.0, 0.0, 0.0],
        };
        app.bolt_click(side);
        assert_eq!(app.bolt.parts.first().map(String::as_str), Some(a.as_str()));
        viewport_frame(&mut app, click(project([500.0, 250.0, 0.0])));
        assert_eq!(app.bolt.parts.last().map(String::as_str), Some(b.as_str()));
        assert!(app.finish_bolt_parts());
        // The same grid line is available for snapping during placement and for ordinary
        // selection after leaving the tool. Click slightly off the first intersection.
        for kind in beamcraft_engine::query::pick::SnapKind::ALL {
            app.selection.set_snap(
                kind,
                kind == beamcraft_engine::query::pick::SnapKind::GridIntersection,
            );
        }
        app.selection.snap_nearest = false;
        app.tools.plane = Some(plane);
        let first = project([150.0, 250.0, 0.0]) + egui::vec2(2.0, 0.0);
        assert!(
            app.grid_scene
                .hit_test(rect, &view, origin, first, None)
                .is_some()
        );
        viewport_frame(&mut app, click(first));
        assert_eq!(app.bolt.point1, Some([150.0, 250.0, 0.0]));
        assert!(app.grid_edit.is_none());
        assert_eq!(app.bench, super::workbench::Bench::Bolt);
        viewport_frame(
            &mut app,
            vec![egui::Event::PointerMoved(project([400.0, 250.0, 0.0]))],
        );
        assert_eq!(app.member_cursor, Some([400.0, 250.0, 0.0]));
        // The group's settings come first: the second point creates it at once.
        app.bolt.name = "Bolts 1".into();
        app.bolt.library = library.to_string_lossy().into_owned();
        app.bolt.designation = "SYN-BOLT-12x50".into();
        app.bolt.offset_start = "50".into();
        app.bolt.spacings = "150".into();
        viewport_frame(&mut app, vec![egui::Event::Text("250".into())]);
        assert_eq!(app.distance_input, "250");
        viewport_frame(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(app.bolt.point2, Some([400.0, 250.0, 0.0]));
        assert!(app.distance_input.is_empty());
        assert!(
            app.bolt.commit_job.is_some(),
            "the second point starts the commit"
        );
        let wait = |app: &mut App| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.bolt.commit_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_bolt();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.bolt.commit_job.is_none(), "the bolt commit timed out");
        };
        wait(&mut app);
        assert!(matches!(app.bolt.note, Some(Ok(_))), "{:?}", app.bolt.note);
        assert!(
            app.bolt.parts.is_empty() && app.bolt.point1.is_none() && app.bolt.point2.is_none()
        );
        let group = |store: &std::path::Path| {
            let reply = run(store, &["bolts"]);
            let groups = reply.get("bolt_groups").and_then(|j| j.array()).unwrap();
            assert_eq!(groups.len(), 1);
            groups[0].clone()
        };
        let made = group(&store);
        let value = |json: &beamcraft_json::Json, key: &str| {
            json.get(key)
                .ok()
                .and_then(|j| j.string().ok())
                .map(str::to_owned)
        };
        let expected = [
            ("name", "Bolts 1"),
            ("count", "2"),
            ("rotation_rad", "0"),
            ("on_plane_mm", "0"),
            ("depth_mm", "-20"),
            ("offset_start_mm", "50"),
            ("spacing_mode", "spacings"),
            ("spacing_value_mm", "0"),
            ("length_mode", "auto"),
            ("washer_under_head", "true"),
            ("washer_under_nut", "true"),
            ("hole_mode", "generate"),
        ];
        for (key, want) in expected {
            assert_eq!(value(&made, key).as_deref(), Some(want), "{key}");
        }
        let strings = |json: &beamcraft_json::Json, key: &str| -> Vec<String> {
            json.get(key)
                .ok()
                .and_then(|j| j.array().ok())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.string().ok().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        assert_eq!(strings(&made, "parts"), [a.as_str(), b.as_str()]);
        assert_eq!(strings(&made, "point1_mm"), ["150", "250", "0"]);
        assert_eq!(strings(&made, "point2_mm"), ["400", "250", "0"]);
        assert_eq!(strings(&made, "plane_normal_mm"), ["0", "0", "-1"]);
        assert_eq!(strings(&made, "spacings_mm"), ["150"]);
        // The same command by hand saves the same group: every user-visible field agrees.
        let _ = run(
            &hand,
            &[
                "create-bolt-group",
                "--name",
                "Bolts 1",
                "--parts",
                &format!("{hand_a},{hand_b}"),
                "--fastener-library",
                library.to_str().unwrap(),
                "--designation",
                "SYN-BOLT-12x50",
                "--point1",
                "150,250,0",
                "--point2",
                "400,250,0",
                "--plane-normal",
                "0,0,-1",
                "--rotation-deg",
                "0",
                "--on-plane",
                "0",
                "--depth",
                "-20",
                "--offset-start",
                "50",
                "--spacings",
                "150",
                "--washer-under-head",
                "true",
                "--washer-under-nut",
                "true",
                "--hole-mode",
                "generate",
            ],
        );
        let by_hand = group(&hand);
        for (key, _) in expected {
            if key == "name" {
                continue;
            }
            assert_eq!(value(&made, key), value(&by_hand, key), "{key}");
        }
        for key in [
            "point1_mm",
            "point2_mm",
            "plane_normal_mm",
            "spacings_mm",
            "fastener",
        ] {
            assert_eq!(strings(&made, key), strings(&by_hand, key), "{key}");
        }
        assert_ne!(
            value(&made, "id"),
            value(&by_hand, "id"),
            "each store names its own group"
        );
        // A non-positive spacing is the engine's refusal through the real command path: it
        // reaches the panel and publishes nothing. The success refreshed the groups listing;
        // the picks wait for it, as any click waits for a command.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while (app.bolt.groups_job.is_some()) && std::time::Instant::now() < deadline {
            app.poll_bolt();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.bolt.groups_job.is_none(),
            "the groups listing timed out"
        );
        app.bolt_click(side);
        app.bolt_click(ray(500.0, 250.0));
        assert!(app.finish_bolt_parts());
        // A lone 0 is one bolt per row; a zero inside a list is refused.
        app.bolt.spacings = "0 80".into();
        app.bolt_click(ray(150.0, 250.0));
        app.bolt_click(ray(400.0, 250.0));
        assert!(
            app.bolt.commit_job.is_some(),
            "the second point starts the refused commit"
        );
        wait(&mut app);
        let refused = match &app.bolt.note {
            Some(Err(message)) => message.clone(),
            other => panic!("a zero spacing must be refused, got {other:?}"),
        };
        assert!(refused.contains("a spacing is positive"), "{refused}");
        assert_eq!(
            run(&store, &["bolts"])
                .get("bolt_groups")
                .and_then(|j| j.array())
                .map(|g| g.len())
                .ok(),
            Some(1),
            "the refusal published nothing"
        );
        // Cancel forgets the picks and publishes nothing.
        app.bolt_click(side);
        app.bolt_click(ray(500.0, 250.0));
        app.bolt_click(ray(150.0, 250.0));
        let cancel = frame(&mut app, vec![])
            .iter()
            .find(|(text, _)| text == "Cancel")
            .map(|(_, pos)| *pos)
            .expect("the Bolt bench shows Cancel");
        frame(&mut app, click(cancel));
        assert_eq!(app.bench, super::workbench::Bench::Select);
        assert!(app.bolt.parts.is_empty() && app.bolt.point1.is_none() && app.bolt.note.is_none());
        viewport_frame(&mut app, click(first));
        assert!(
            app.grid_edit.is_some(),
            "ordinary selection can pick the grid"
        );
        assert_eq!(
            run(&store, &["bolts"])
                .get("bolt_groups")
                .and_then(|j| j.array())
                .map(|g| g.len())
                .ok(),
            Some(1),
            "the cancel published nothing"
        );
        // Dependent bolt copying in the UI: copying one plate alone does not copy the 2-plate
        // bolt group, whereas copying both connected plates together copies the bolt group too.
        let wait_edit = |app: &mut App| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.edit_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_edit();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.edit_job.is_none(), "the copy job timed out");
        };
        app.grid_edit = None;
        app.selected_many.clear();
        app.editor.select(crate::edit::ElementInfo {
            id: a.clone(),
            kind: "plate".into(),
            name: "A".into(),
            translation_mm: [0.0, 0.0, 0.0],
            contour: None,
        });
        app.arm_two_point(crate::edit::EditKind::Copy);
        app.accept_two_point([0.0, 0.0, 0.0]);
        app.accept_two_point([0.0, 700.0, 0.0]);
        wait_edit(&mut app);
        assert_eq!(
            run(&store, &["bolts"])
                .get("bolt_groups")
                .and_then(|j| j.array())
                .map(|g| g.len())
                .ok(),
            Some(1),
            "copying one plate of a 2-plate joint must not copy the bolt group"
        );
        app.selected_many = vec![a.clone(), b.clone()];
        app.arm_two_point(crate::edit::EditKind::Copy);
        app.accept_two_point([0.0, 0.0, 0.0]);
        app.accept_two_point([0.0, 1400.0, 0.0]);
        wait_edit(&mut app);
        assert_eq!(
            run(&store, &["bolts"])
                .get("bolt_groups")
                .and_then(|j| j.array())
                .map(|g| g.len())
                .ok(),
            Some(2),
            "copying all connected plates copies the bolt group automatically"
        );
        // The `Bolt holes` ribbon button creates a single-part hole-only group (`Create holes`).
        let bolt_holes_btn = frame(&mut app, vec![])
            .iter()
            .find(|(text, _)| text == "Bolt holes")
            .map(|(_, pos)| *pos)
            .expect("the Steel ribbon shows Bolt holes");
        frame(&mut app, click(bolt_holes_btn));
        assert_eq!(app.bench, super::workbench::Bench::Bolt);
        assert!(app.bolt.hole_only_tool);
        app.bolt_click(side);
        assert_eq!(app.bolt.parts, vec![a.clone()]);
        assert!(app.finish_bolt_parts(), "1 part finishes cleanly");
        // A hole group names no fastener: only the hole diameter is given.
        app.bolt.library.clear();
        app.bolt.designation.clear();
        app.bolt.hole_diameter = "18".into();
        app.bolt.spacings = "150".into();
        // The hole form lists hole properties only: no fastener, washers or bolt wording.
        let shown = frame(&mut app, vec![]);
        for wanted in ["New holes", "Diameter, mm", "Hole type", "Hole dist X, mm"] {
            assert!(shown.iter().any(|(text, _)| text == wanted), "{wanted}");
        }
        for unwanted in [
            "Fastener",
            "Standard",
            "Clearance, mm",
            "Washer under head",
            "Bolt dist X, mm",
            "Create bolts",
        ] {
            assert!(
                !shown.iter().any(|(text, _)| text == unwanted),
                "{unwanted}"
            );
        }
        assert!(
            shown.iter().any(|(text, _)| text == "Create holes"),
            "the Bolt holes mode shows Create holes"
        );
        // The second point creates the group with the settings above.
        app.bolt_click(ray(150.0, 120.0));
        app.bolt_click(ray(400.0, 120.0));
        assert!(app.bolt.commit_job.is_some());
        wait(&mut app);
        assert!(matches!(app.bolt.note, Some(Ok(_))), "{:?}", app.bolt.note);
        let groups_after = run(&store, &["bolts"]);
        let listed_after = groups_after
            .get("bolt_groups")
            .and_then(|j| j.array())
            .unwrap();
        assert_eq!(listed_after.len(), 3);
        assert!(
            listed_after
                .iter()
                .any(|g| value(g, "hole_mode").as_deref() == Some("only")
                    && value(g, "hole_diameter_mm").as_deref() == Some("18")
                    && strings(g, "parts") == [a.as_str()]),
            "1-part hole group of its own diameter must be committed"
        );
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_bolt_bench_loads_and_updates_a_group_through_the_model_worker() {
        let mut app =
            headless().expect("a native/software adapter is required for modelling acceptance");
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("bc-bolt-edit-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("model");
        let hand = root.join("hand");
        for folder in [&store, &hand] {
            std::fs::create_dir_all(folder).unwrap();
        }
        app.source.store = store.clone();
        let run = |store: &std::path::Path, args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .args(["--store", store.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/libraries/synthetic-fasteners.usda");
        // Two stacked plates, then one placed group, in both stores by hand, so the bench's
        // update and the CLI's must agree field by field.
        let parts_of = |store: &std::path::Path, low: &str, high: &str| {
            for (id, z) in [(low, "0"), (high, "10")] {
                run(
                    store,
                    &[
                        "create-plate",
                        "--width",
                        "1000",
                        "--length",
                        "500",
                        "--thickness",
                        "10",
                        "--name",
                        "P",
                        "--new-id",
                        id,
                        "--translation",
                        &format!("0,0,{z}"),
                    ],
                );
            }
            vec![low.to_owned(), high.to_owned()]
        };
        let group_args = |store_parts: &[String]| {
            let joined = store_parts.join(",");
            let args = vec![
                "create-bolt-group".to_owned(),
                "--name".to_owned(),
                "G1".to_owned(),
                "--parts".to_owned(),
                joined,
                "--fastener-library".to_owned(),
                library.to_string_lossy().into_owned(),
                "--designation".to_owned(),
                "SYN-BOLT-12x50".to_owned(),
                "--point1".to_owned(),
                "100,250,0".to_owned(),
                "--point2".to_owned(),
                "600,250,0".to_owned(),
                "--plane-normal".to_owned(),
                "0,0,1".to_owned(),
                "--rotation-deg".to_owned(),
                "0".to_owned(),
                "--on-plane".to_owned(),
                "0".to_owned(),
                "--depth".to_owned(),
                "0".to_owned(),
                "--offset-start".to_owned(),
                "50".to_owned(),
                "--spacings".to_owned(),
                "150".to_owned(),
                "--washer-under-head".to_owned(),
                "true".to_owned(),
                "--washer-under-nut".to_owned(),
                "true".to_owned(),
                "--hole-mode".to_owned(),
                "generate".to_owned(),
            ];
            args
        };
        let store_parts = parts_of(
            &store,
            "019a7bf0-0000-7000-8000-00000071d001",
            "019a7bf0-0000-7000-8000-00000071d002",
        );
        let hand_parts = parts_of(
            &hand,
            "019a7bf0-0000-7000-8000-00000071d101",
            "019a7bf0-0000-7000-8000-00000071d102",
        );
        run(
            &store,
            &group_args(&store_parts)
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        );
        run(
            &hand,
            &group_args(&hand_parts)
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        );
        let group_id = |store: &std::path::Path| {
            let reply = run(store, &["bolts"]);
            let groups = reply.get("bolt_groups").and_then(|j| j.array()).unwrap();
            assert_eq!(groups.len(), 1);
            groups[0]
                .get("id")
                .ok()
                .and_then(|j| j.string().ok())
                .unwrap()
                .to_owned()
        };
        // The bench's opening listing carries the placed group, as a reload delivers the model.
        let snapshot = Arc::new(crate::source::load_store(&store).unwrap());
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.header(ui);
                    app.ribbon(ui);
                    app.status_bar(ui);
                    app.inspector(ui);
                    app.project_browser(ui);
                    egui::CentralPanel::default().show(ui, |_| {});
                },
            );
            let labels: Vec<(String, egui::Pos2)> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        Some((
                            text.galley.text().to_owned(),
                            text.pos + text.galley.size() / 2.0,
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            output.drop_without_applying_deltas();
            labels
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let wait_for_model = |app: &mut App| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.bolt.commit_job.is_some()
                || app.bolt.groups_job.is_some()
                || app.bolt.catalogue_job.is_some()
                || app.weld.reading()
                || app.reload_job.is_some()
            {
                assert!(std::time::Instant::now() < deadline, "bolt edit timed out");
                app.poll_bolt();
                app.poll_weld();
                app.poll_reload();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let target = group_id(&store);
        app.set_bench(super::workbench::Bench::Select);
        app.editor
            .select_kind(target.clone(), "bolt group", "G1".into());
        app.props.load(
            &target,
            Err(ToolError::local("NOT_FOUND", "no part properties")),
        );
        app.bolt_load();
        wait_for_model(&mut app);
        // Selecting the bolt group fills its Properties form with the stored spec and shows
        // pure properties without inline prose hints; Copy/Move shortcuts never arm a two-point
        // line picker on a bolt group.
        let initial_labels = frame(&mut app, vec![]);
        wait_for_model(&mut app);
        let initial_labels = if initial_labels
            .iter()
            .any(|(t, _)| t == "Reading the bolt group…")
        {
            frame(&mut app, vec![])
        } else {
            initial_labels
        };
        assert_eq!(app.bolt.edit_target.as_deref(), Some(target.as_str()));
        assert_eq!(app.bolt.name, "G1");
        assert_eq!(app.bolt.parts, store_parts);
        assert_eq!(app.bolt.point1, Some([100.0, 250.0, 0.0]));
        assert_eq!(app.bolt.offset_start, "50");
        assert_eq!(app.bolt.spacings, "150");
        assert_eq!(app.bolt.normal, Some([0.0, 0.0, 1.0]));
        assert!(
            !initial_labels
                .iter()
                .any(|(text, _)| text.contains("Type 3*100 150")),
            "properties keep prose hints in tooltips, not inline rows"
        );
        app.arm_two_point(crate::edit::EditKind::Copy);
        assert!(app.two_point.is_none());
        app.arm_two_point(crate::edit::EditKind::Move);
        assert!(app.two_point.is_none());

        // The properties footer gates its actions: on an untouched form Apply must stay inert,
        // and Cancel must restore the stored values without a write or a model move.
        let idle_labels = frame(&mut app, vec![]);
        let apply_idle = idle_labels
            .iter()
            .find(|(text, _)| text == "Apply")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("bolt properties show Apply, got {:?}", idle_labels));
        frame(&mut app, click(apply_idle));
        assert!(
            app.bolt.commit_job.is_none(),
            "Apply on an untouched form must not start a commit"
        );
        let stored_head = app.props.head_stamp().cloned();
        app.bolt.spacings = "120,130".into();
        let cancel_labels = frame(&mut app, vec![]);
        let cancel_pos = cancel_labels
            .iter()
            .find(|(text, _)| text == "Cancel")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("bolt properties show Cancel, got {:?}", cancel_labels));
        frame(&mut app, click(cancel_pos));
        assert_eq!(
            app.bolt.spacings, "150",
            "Cancel restores the stored spacing"
        );
        assert_eq!(app.bolt.offset_start, "50");
        assert!(app.bolt.commit_job.is_none(), "Cancel writes nothing");
        assert_eq!(
            app.props.head_stamp().cloned(),
            stored_head,
            "Cancel keeps the head stamp"
        );

        // Editing in Properties and clicking Apply runs the same `update-bolt-group` a user types.
        app.bolt.offset_start = "70".into();
        app.bolt.spacings = "120,130".into();
        let edit_labels = frame(&mut app, vec![]);
        let apply_pos = edit_labels
            .iter()
            .find(|(text, _)| text == "Apply")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("bolt properties show Apply, got {:?}", edit_labels));
        frame(&mut app, click(apply_pos));
        assert!(app.bolt.commit_job.is_some(), "Apply starts the update");
        wait_for_model(&mut app);
        assert!(matches!(app.bolt.note, Some(Ok(_))), "{:?}", app.bolt.note);
        let value = |json: &beamcraft_json::Json, key: &str| {
            json.get(key)
                .ok()
                .and_then(|j| j.string().ok())
                .map(str::to_owned)
        };
        let strings = |json: &beamcraft_json::Json, key: &str| -> Vec<String> {
            json.get(key)
                .ok()
                .and_then(|j| j.array().ok())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.string().ok().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let made = run(&store, &["bolts"]);
        let made = made.get("bolt_groups").and_then(|j| j.array()).unwrap()[0].clone();
        assert_eq!(value(&made, "offset_start_mm").as_deref(), Some("70"));
        assert_eq!(value(&made, "count").as_deref(), Some("3"));
        assert_eq!(strings(&made, "spacings_mm"), ["120", "130"]);
        let hand_target = group_id(&hand);
        run(
            &hand,
            &[
                "update-bolt-group",
                "--target",
                &hand_target,
                "--name",
                "G1",
                "--parts",
                &hand_parts.join(","),
                "--point1",
                "100,250,0",
                "--point2",
                "600,250,0",
                "--plane-normal",
                "0,0,1",
                "--rotation-deg",
                "0",
                "--on-plane",
                "0",
                "--depth",
                "0",
                "--offset-start",
                "70",
                "--spacings",
                "120,130",
                "--washer-under-head",
                "true",
                "--washer-under-nut",
                "true",
                "--hole-mode",
                "generate",
            ],
        );
        let by_hand = run(&hand, &["bolts"]);
        let by_hand = by_hand.get("bolt_groups").and_then(|j| j.array()).unwrap()[0].clone();
        for key in [
            "name",
            "count",
            "rotation_rad",
            "on_plane_mm",
            "depth_mm",
            "offset_start_mm",
            "spacing_mode",
            "spacing_value_mm",
            "length_mode",
            "length_mm",
            "washer_under_head",
            "washer_under_nut",
            "hole_mode",
            "hole_clearance_mm",
        ] {
            assert_eq!(value(&made, key), value(&by_hand, key), "{key}");
        }
        for key in [
            "point1_mm",
            "point2_mm",
            "plane_normal_mm",
            "spacings_mm",
            "fastener",
        ] {
            assert_eq!(strings(&made, key), strings(&by_hand, key), "{key}");
        }
        frame(&mut app, vec![]);
        assert_eq!(app.bolt.edit_target.as_deref(), Some(target.as_str()));
        assert_eq!(app.bolt.parts, store_parts);
        app.bolt.repin = true;
        // A repin takes the catalogue's entry: with no fastener chosen the form refuses.
        app.bolt.catalogue_job = None;
        let saved_designation = std::mem::take(&mut app.bolt.designation);
        let apply_now = frame(&mut app, vec![])
            .iter()
            .find(|(text, _)| text == "Apply")
            .map(|(_, pos)| *pos)
            .expect("bolt properties still show Apply");
        frame(&mut app, click(apply_now));
        assert!(app.bolt.commit_job.is_none(), "the form refused the repin");
        let refused = match &app.bolt.note {
            Some(Err(message)) => message.clone(),
            other => panic!("a repin without a fastener must refuse, got {other:?}"),
        };
        assert!(refused.contains("Fastener"), "{refused}");
        app.bolt.repin = false;
        app.bolt.designation = saved_designation;
        app.bolt.note = None;

        // Switching to the Bolt bench enters clean creation mode without keeping the edited group.
        app.set_bench(super::workbench::Bench::Bolt);
        assert!(app.bolt.edit_target.is_none());
        assert!(app.bolt.parts.is_empty());
        wait_for_model(&mut app);
        assert_eq!(
            run(&store, &["bolts"])
                .get("bolt_groups")
                .and_then(|j| j.array())
                .map(|g| g.len())
                .ok(),
            Some(1),
            "the update remained one atomic edit"
        );

        app.set_bench(super::workbench::Bench::Select);
        app.editor
            .select_kind(target.clone(), "bolt group", "G1".into());
        app.props.load(
            &target,
            Err(ToolError::local("NOT_FOUND", "no part properties")),
        );
        let selected = std::slice::from_ref(&target);
        let centre_count = |app: &mut App| {
            let snapshot = &app.loaded.as_ref().unwrap().snapshot;
            let centres = app.bolt.selected_centres(selected, snapshot);
            centres.first().map(|group| group.bearings_mm.len())
        };
        assert_eq!(centre_count(&mut app), Some(3));
        frame(&mut app, vec![]);
        let apply = |app: &mut App| {
            let labels = frame(app, vec![]);
            let (_, pos) = labels.iter().find(|(text, _)| text == "Apply").unwrap();
            frame(app, click(*pos));
            assert!(
                app.bolt.commit_job.is_some(),
                "Apply starts the property edit"
            );
        };
        let before = app.props.head_stamp().cloned().unwrap();
        // Closely spaced rows cause overlapping holes. Keep the previous revision, show the
        // reason in the status bar and keep the typed value so it can be corrected.
        app.bolt.row_spacings = "5".into();
        apply(&mut app);
        wait_for_model(&mut app);
        assert!(
            frame(&mut app, vec![])
                .iter()
                .any(|(text, _)| { text.contains("Bolt holes must fit inside the plate") })
        );
        assert_eq!(app.props.head_stamp(), Some(&before));
        assert_eq!(app.bolt.row_spacings, "5");
        assert_eq!(centre_count(&mut app), Some(3));

        app.bolt.row_spacings = "70".into();
        apply(&mut app);
        wait_for_model(&mut app);
        assert!(
            frame(&mut app, vec![])
                .iter()
                .any(|(text, _)| text.starts_with("Updated bolt group."))
        );
        assert_eq!(
            app.props.head_stamp().unwrap().sequence,
            before.sequence + 1
        );
        assert_eq!(app.bolt.row_spacings, "70");
        let snapshot = &app.loaded.as_ref().unwrap().snapshot;
        let centres = app.bolt.selected_centres(selected, snapshot);
        let group = centres.first().unwrap();
        assert_eq!(group.point1_mm, [100.0, 250.0, 0.0]);
        assert_eq!(group.point2_mm, [600.0, 250.0, 0.0]);
        assert_eq!(group.bearings_mm.len(), 6);
        assert!(group.bearings_mm.contains(&[170.0, 215.0, 0.0]));
        assert!(group.bearings_mm.contains(&[170.0, 285.0, 0.0]));
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 600.0));
        let origin = app.view_origin();
        let plane = beamcraft_engine::work_plane::WorkPlane::new(
            [500.0, 250.0, 0.0],
            [1., 0., 0.],
            [0., 1., 0.],
        )
        .unwrap();
        let pane = app.views.active_pane_mut().unwrap();
        pane.camera = crate::camera::Camera::aligned_to(plane, origin, 1200.0, 1200.0).unwrap();
        let key = pane.key;
        let drawn = egui::Context::default().run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                let response = ui.allocate_rect(rect, egui::Sense::click());
                app.draw_pane(ui, key, rect, response, None).unwrap();
            },
        );
        assert_eq!(
            drawn
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(&shape.shape, egui::Shape::Circle(circle) if circle.radius == 4.0)
                })
                .count(),
            6,
            "the selected group draws one centre marker per fastener"
        );
        assert_eq!(
            drawn
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(
                        &shape.shape,
                        egui::Shape::Rect(rect) if rect.rect.size() == egui::Vec2::splat(8.0)
                    )
                })
                .count(),
            2,
            "the selected group draws distinct start and end point handles"
        );
        drawn.drop_without_applying_deltas();
        // Convert the same two-row group in both directions. Its original synthetic
        // fastener is absent from the project catalogue, but its pin supplies the diameter.
        let labels = frame(&mut app, vec![]);
        assert!(labels.iter().any(|(label, _)| label == "…"));
        assert!(
            !labels
                .iter()
                .any(|(label, _)| label.contains("Open Bolt Catalogue"))
        );
        app.change_bolt_mode(super::bolt_panel::Holes::Only);
        assert_eq!(app.bolt.hole_diameter, "13.5");
        apply(&mut app);
        wait_for_model(&mut app);
        frame(&mut app, vec![]);
        assert_eq!(
            app.bolt.holes,
            super::bolt_panel::Holes::Only,
            "{:?}",
            app.bolt.note
        );
        assert!(app.bolt.pinned_digest.is_none());
        assert_eq!(app.bolt.row_spacings, "70");
        assert_eq!(group_id(&store), target);
        app.change_bolt_mode(super::bolt_panel::Holes::Generate);
        app.open_bolt_catalog();
        app.select_catalog_bolt("ISO-M12");
        assert_eq!(app.bolt.edit_target.as_deref(), Some(target.as_str()));
        apply(&mut app);
        wait_for_model(&mut app);
        frame(&mut app, vec![]);
        assert!(app.bolt.pinned_digest.is_some(), "{:?}", app.bolt.note);
        assert_eq!(app.bolt.designation, "ISO-M12");
        assert_eq!(app.bolt.row_spacings, "70");
        assert_eq!(app.bolt.point1, Some([100.0, 250.0, 0.0]));
        assert_eq!(app.bolt.parts, store_parts);
        assert_eq!(group_id(&store), target);
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_pass_bench_cuts_a_bent_plate_through_the_model_worker() {
        let Some(mut app) = headless() else {
            return;
        };
        let cli = workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("bc-pass-{}-{nanos}", std::process::id()));
        let store = root.join("model");
        let hand = root.join("hand");
        for folder in [&store, &hand] {
            std::fs::create_dir_all(folder).unwrap();
        }
        // The two stores carry the same blank and the same fold: the bench's result and the
        // CLI's own `cut-by-pass` must agree, as the bolt bench's does with its hand store.
        let run = |store: &Path, args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .args(["--store", store.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        let plate_in = |store: &Path, new_id: &str, fold_op: &str, fold_host: &str| {
            let created = run(
                store,
                &[
                    "create-plate",
                    "--width",
                    "400",
                    "--length",
                    "200",
                    "--thickness",
                    "10",
                    "--new-id",
                    new_id,
                    "--translation",
                    "100,200,30.24",
                ],
            );
            let id = created
                .get("plate")
                .and_then(|p| p.get("element_id"))
                .and_then(|j| j.string())
                .unwrap()
                .to_owned();
            run(
                store,
                &[
                    "bend-plate",
                    "--id",
                    &id,
                    "--operation-id",
                    fold_op,
                    "--op-id",
                    fold_host,
                    "--kind",
                    "fold",
                    "--point-a",
                    "200,0,0",
                    "--point-b",
                    "200,200,0",
                    "--radius",
                    "8",
                    "--angle-rad",
                    "1.5707963267948966",
                ],
            );
            id
        };
        let id = plate_in(
            &store,
            "019a7bf0-0000-7000-8000-00000071c001",
            "019a7bf0-0000-7000-8000-0000000000b1",
            "019a7bf0-0000-7000-8000-0000000000b2",
        );
        let hand_id = plate_in(
            &hand,
            "019a7bf0-0000-7000-8000-00000071c101",
            "019a7bf0-0000-7000-8000-0000000000b3",
            "019a7bf0-0000-7000-8000-0000000000b4",
        );
        fn volume_of(reply: &beamcraft_json::Json, id: &str) -> f64 {
            reply
                .get("plates")
                .and_then(|j| j.array())
                .unwrap()
                .iter()
                .find(|p| p.get("element_id").ok().and_then(|j| j.string().ok()) == Some(id))
                .and_then(|p| p.get("quantities").ok())
                .and_then(|q| q.get("volume").ok())
                .and_then(|v| v.get("mm3").ok())
                .and_then(|v| v.float().ok())
                .unwrap_or_else(|| panic!("plate {id} has no volume"))
        }
        // The window shows the accepted revision, as a reload delivers it.
        let snapshot = Arc::new(crate::source::load_store(&store).unwrap());
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        app.source.store = store.clone();
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.header(ui);
                    app.ribbon(ui);
                    app.status_bar(ui);
                    app.inspector(ui);
                    app.project_browser(ui);
                    egui::CentralPanel::default().show(ui, |_| {});
                },
            );
            let labels: Vec<(String, egui::Pos2)> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        Some((
                            text.galley.text().to_owned(),
                            text.pos + text.galley.size() / 2.0,
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            output.drop_without_applying_deltas();
            labels
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        // The ribbon's Pass button opens the bench, as a user's click does.
        let pass_button = frame(&mut app, vec![])
            .iter()
            .find(|(text, _)| text == "Pass")
            .map(|(_, pos)| *pos)
            .expect("the ribbon shows the Pass button");
        frame(&mut app, click(pass_button));
        assert_eq!(app.bench, super::workbench::Bench::Pass);
        // The first click picks the bent plate through its first leg and fills the pass's
        // start with the hit point, in the world coordinates the panel reads.
        let ray = |x, y| crate::edit::Ray {
            origin: [x, y, 500.0],
            direction: [0.0, 0.0, -1.0],
        };
        app.pass_click(ray(400.0, 300.0));
        assert_eq!(
            app.pass.part.as_deref(),
            Some(id.as_str()),
            "the pick missed: {:?}",
            app.pass.note
        );
        // The fold lifts the first leg; its flat run lies on the far side (world x 400), and
        // the down-ray hits its top face at the placement's z + 5.
        let hit = |axis: usize| {
            app.pass.point[axis]
                .trim()
                .parse::<f64>()
                .expect("the pick filled the point field")
        };
        assert!((hit(0) - 400.0).abs() <= 1.0, "world x, got {}", hit(0));
        assert!((hit(1) - 300.0).abs() <= 1.0, "world y, got {}", hit(1));
        // The top face sits at z = 35.24, which one-decimal formatting would move 0.04 mm
        // into the material (35.2) and the engine would refuse the bench's own point as
        // blind: the field keeps the hit's full precision.
        assert!(
            (hit(2) - 35.24).abs() <= 1e-9,
            "full-precision z, got {}",
            hit(2)
        );
        // The start stays where the click hit (on the entry face): the command takes the
        // part's local line and the engine admits a start on the face within its own
        // tolerance, so the click-filled flow commits unedited.
        app.pass.depth = "40".into();
        app.pass.diameter = "12".into();
        let cut = frame(&mut app, vec![])
            .iter()
            .find(|(text, _)| text == "Cut pass")
            .map(|(_, pos)| *pos)
            .expect("the Pass bench shows Cut pass");
        frame(&mut app, click(cut));
        assert!(app.pass.commit_job.is_some(), "the click starts the commit");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.pass.commit_job.is_some() && std::time::Instant::now() < deadline {
            app.poll_pass();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.pass.commit_job.is_none(), "the pass commit timed out");
        assert!(
            matches!(&app.pass.note, Some(Ok(note)) if note.contains("1 portion")),
            "{:?}",
            app.pass.note
        );
        let made = app
            .pass
            .result
            .as_ref()
            .expect("the pass reported its result");
        assert!(!made.replayed);
        assert_eq!(made.portions.len(), 1);
        let portion = &made.portions[0];
        assert_eq!(portion.portion, 0);
        assert!(
            beamcraft_model::id::OpId::parse(&portion.operation_id).is_ok(),
            "{}",
            portion.operation_id
        );
        assert!((portion.centre_mm[0] - 300.0).abs() <= 1e-6, "{portion:?}");
        assert!((portion.centre_mm[1] - 100.0).abs() <= 1e-6, "{portion:?}");
        let centre = format!(
            "{}, {}",
            crate::edit::mm_text(portion.centre_mm[0]),
            crate::edit::mm_text(portion.centre_mm[1])
        );
        // The result section paints the portion row with its record identity and its
        // developed centre on their own rows.
        let labels = frame(&mut app, vec![]);
        assert!(
            labels.iter().any(|(text, _)| text == "Portion 0"),
            "missing the portion row in {:?}",
            labels.iter().map(|(text, _)| text).collect::<Vec<_>>()
        );
        assert!(
            labels.iter().any(|(text, _)| text == &centre),
            "missing the centre row {centre} in {:?}",
            labels.iter().map(|(text, _)| text).collect::<Vec<_>>()
        );
        // The store holds exactly what the CLI's own cut-by-pass writes for the same pass,
        // in the hand store the bench never touched.
        run(
            &hand,
            &[
                "cut-by-pass",
                "--id",
                &hand_id,
                "--operation-id",
                "019a7bf0-0000-7000-8000-0000000000b5",
                "--point",
                "300,100,5",
                "--direction",
                "0,0,-1",
                "--depth",
                "40",
                "--diameter",
                "12",
            ],
        );
        let listed = run(&store, &["inspect-elements"]);
        let hand_listed = run(&hand, &["inspect-elements"]);
        let volume = volume_of(&listed, &id);
        let hand_volume = volume_of(&hand_listed, &hand_id);
        assert!(
            (volume - hand_volume).abs() <= 1e-6 * hand_volume,
            "store {volume} vs hand {hand_volume}"
        );
        assert!(
            volume < 10.0 * 400.0 * 200.0 - 1000.0,
            "the pass removed its prism from {volume}"
        );
        // A pass through the bend region refuses with its code and leaves the store alone;
        // the Cut pass click itself retires the first pass's result rows.
        let before = run(&store, &["open-revision"]);
        app.pass.part = Some(id.clone());
        app.pass.point = ["300".into(), "300".into(), "50".into()];
        let cut = frame(&mut app, vec![])
            .iter()
            .find(|(text, _)| text == "Cut pass")
            .map(|(_, pos)| *pos)
            .expect("the Pass bench still shows Cut pass");
        frame(&mut app, click(cut));
        assert!(
            app.pass.result.is_none(),
            "the new request retires the first pass's result"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.pass.commit_job.is_some() && std::time::Instant::now() < deadline {
            app.poll_pass();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.pass.commit_job.is_none(), "the refusal timed out");
        assert!(
            matches!(&app.pass.note, Some(Err(note)) if note.contains("UNSUPPORTED_GEOMETRY")),
            "{:?}",
            app.pass.note
        );
        assert_eq!(before, run(&store, &["open-revision"]), "the store changed");
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn typed_length_and_o_create_a_spatial_plate_through_real_keyboard_events() {
        let mut app =
            headless().expect("a native/software adapter is required for construction input");
        let cli = workspace_cli();
        assert!(cli.is_file(), "build beamcraft-cli before input acceptance");
        let root = std::env::temp_dir().join(format!(
            "bc-length-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        app.source.store = root.clone();
        app.loaded = None;
        app.set_bench(super::workbench::Bench::Plate);
        let ctx = egui::Context::default();
        let frame = |app: &mut App, mut events: Vec<egui::Event>| {
            let released = events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key,
                        physical_key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some(egui::Event::Key {
                        key: *key,
                        physical_key: *physical_key,
                        pressed: false,
                        repeat: false,
                        modifiers: *modifiers,
                    }),
                    _ => None,
                })
                .collect::<Vec<_>>();
            events.extend(released);
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| app.construction_keyboard(ui.ctx()),
            )
            .drop_without_applying_deltas()
        };
        let key = |key, repeat| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: egui::Modifiers::NONE,
        };
        app.plate_draft.push([0.; 3]).unwrap();
        app.plate_hover = Some([3., 4., 12.]);
        frame(
            &mut app,
            vec![
                egui::Event::Text("500".into()),
                key(egui::Key::Enter, false),
            ],
        );
        let p = *app.plate_draft.points().last().unwrap();
        assert!((p.iter().map(|v| v * v).sum::<f64>().sqrt() - 500.).abs() < 1e-9);
        assert!(
            app.job.is_none(),
            "numeric Enter adds a vertex, never finishes the plate"
        );
        frame(&mut app, vec![key(egui::Key::Enter, true)]);
        assert_eq!(app.plate_draft.points().len(), 2);
        assert!(app.job.is_none());
        app.plate_draft.clear();
        app.plate_draft.push([0.; 3]).unwrap();
        frame(&mut app, vec![key(egui::Key::O, false)]);
        assert!(app.selection.orthogonal);
        // The same orthogonal engine resolver used by cursor preview selects a genuine Z ray.
        let z = beamcraft_engine::coordinate::orthogonal_cursor(
            [0.; 3],
            [1000., -1000., 1000.],
            [-1000., 1000., -400.],
            None,
        )
        .unwrap();
        app.plate_hover = Some(z);
        frame(
            &mut app,
            vec![
                egui::Event::Text("500".into()),
                key(egui::Key::Enter, false),
            ],
        );
        assert_eq!(app.plate_draft.points().last(), Some(&[0., 0., 500.]));
        app.plate_hover = Some([200., 2., 500.]);
        frame(
            &mut app,
            vec![
                egui::Event::Text("300".into()),
                key(egui::Key::Enter, false),
            ],
        );
        assert_eq!(app.plate_draft.points().last(), Some(&[300., 0., 500.]));
        app.plate_hover = Some([300., 0., -10.]);
        frame(
            &mut app,
            vec![
                egui::Event::Text("500".into()),
                key(egui::Key::Enter, false),
            ],
        );
        assert_eq!(app.plate_draft.points().last(), Some(&[300., 0., 0.]));
        assert!(
            app.tools.plane.is_none(),
            "contour frame must not replace the session frame"
        );
        frame(&mut app, vec![key(egui::Key::Enter, false)]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.job.is_some() && std::time::Instant::now() < deadline {
            app.poll_commit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.job.is_none() && app.last_commit_ok,
            "{:?}",
            app.tool_note
        );
        assert!(app.tools.plane.is_none());
        let output = std::process::Command::new(&cli)
            .args(["inspect-elements", "--store", root.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success());
        let json =
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
        let plate = &json.get("plates").unwrap().array().unwrap()[0];
        assert_eq!(
            plate
                .get("quantities")
                .unwrap()
                .get("volume")
                .unwrap()
                .get("mm3")
                .unwrap()
                .float()
                .unwrap(),
            1_500_000.
        );
        let profile = std::process::Command::new(&cli)
            .args([
                "define-profile",
                "--store",
                root.to_str().unwrap(),
                "--width",
                "100",
                "--height",
                "200",
            ])
            .output()
            .unwrap();
        assert!(profile.status.success());
        let profile =
            beamcraft_json::decode(&profile.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
        app.tools.member.profile = Some(
            profile
                .get("definition")
                .unwrap()
                .get("digest")
                .unwrap()
                .string()
                .unwrap()
                .into(),
        );
        app.set_bench(super::workbench::Bench::Beam);
        app.selection.orthogonal = false;
        app.loaded = None;
        app.place_beam(crate::edit::Ray {
            origin: [0., 0., 5000.],
            direction: [0., 0., -1.],
        });
        app.beam_hover = Some([3., 4., 12.]);
        // A viewport/button focus is not a text field and must not swallow length input.
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("viewport-input-regression")));
        frame(
            &mut app,
            vec![
                egui::Event::Text("10000".into()),
                key(egui::Key::Backspace, false),
            ],
        );
        assert_eq!(app.distance_input, "1000");
        assert_eq!(app.distance_aim, Some([3., 4., 12.]));
        // Moving the cursor while typing keeps the direction captured by the first digit.
        app.beam_hover = Some([100., 0., 0.]);
        frame(&mut app, vec![key(egui::Key::Enter, false)]);
        assert!(app.job.is_some(), "{:?}", app.tool_note);
        frame(&mut app, vec![key(egui::Key::Enter, true)]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.job.is_some() && std::time::Instant::now() < deadline {
            app.poll_commit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.last_commit_ok && app.job.is_none(),
            "{:?}",
            app.tool_note
        );
        let output = std::process::Command::new(&cli)
            .args(["inspect-elements", "--store", root.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success());
        let json =
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
        let members = json.get("members").unwrap().array().unwrap();
        assert_eq!(members.len(), 1);
        let axis = members[0].get("axis_points_mm").unwrap().array().unwrap();
        let start = axis[0].array().unwrap();
        let end = axis[1].array().unwrap();
        let delta = start
            .iter()
            .zip(end)
            .map(|(a, b)| b.float().unwrap() - a.float().unwrap())
            .collect::<Vec<_>>();
        assert!((delta.iter().map(|v| v * v).sum::<f64>().sqrt() - 1000.).abs() < 1e-8);
        assert!(
            delta
                .iter()
                .zip([3000. / 13., 4000. / 13., 12000. / 13.])
                .all(|(a, b)| (a - b).abs() < 1e-8)
        );
        drop(app);
        assert!(root.is_absolute() && root.file_name().is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bay_midpoint_preview_and_triangle_selection_use_real_exported_geometry() {
        use beamcraft_engine::query::{feature::element_edges, pick::SnapKind};
        let mut app =
            headless().expect("a native/software adapter is required for construction acceptance");
        let cli = workspace_cli();
        let root = std::env::temp_dir().join(format!(
            "bc-bay-outline-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let run = |command: &str, args: &[&str]| {
            let out = std::process::Command::new(&cli)
                .arg(command)
                .args(["--store", root.to_str().unwrap()])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            beamcraft_json::decode(&out.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        run(
            "create-grid",
            &[
                "--name",
                "Bays",
                "--u-expression",
                "0 1000 2000",
                "--v-expression",
                "0 800 1200",
            ],
        );
        let plate = run(
            "create-plate",
            &[
                "--contour",
                "0,0;0,800;1000,0",
                "--normalize-winding",
                "true",
                "--thickness",
                "10",
                "--translation",
                "5000,5000,0",
            ],
        );
        let id = beamcraft_engine::ElementId::parse(
            plate
                .get("plate")
                .unwrap()
                .get("element_id")
                .unwrap()
                .string()
                .unwrap(),
        )
        .unwrap();
        app.source.store = root.clone();
        let reload = crate::source::refresh_store(&root, &crate::source::Known::default(), None);
        deliver(&mut app, reload);
        app.set_bench(super::workbench::Bench::Plate);
        for kind in SnapKind::ALL {
            app.selection.set_snap(kind, kind == SnapKind::Midpoint);
        }
        app.selection.snap_nearest = false;
        let origin = app.loaded.as_ref().unwrap().summary.origin_mm;
        let local = std::array::from_fn(|i| ([500., 0., 0.][i] - origin[i]) as f32);
        let aspect = app.aspect();
        app.views
            .active_pane_mut()
            .unwrap()
            .camera
            .fit(local, 2000., aspect)
            .unwrap();
        for orthographic in [false, true] {
            app.views
                .active_pane_mut()
                .unwrap()
                .camera
                .set_projection(orthographic);
            app.plate_draft.clear();
            let view = app
                .views
                .active_pane()
                .unwrap()
                .camera
                .view(app.aspect())
                .unwrap();
            let [x, y, _] = view.project(local);
            let ray = crate::edit::ray_through(
                &view,
                [
                    x + 4. / (app.views.active_pane().unwrap().body.height() * app.aspect()),
                    y,
                ],
                origin,
            )
            .unwrap();
            let (point, kind) = app.creation_hit(ray, true).unwrap();
            assert_eq!(kind, Some(SnapKind::Midpoint));
            assert!(
                point
                    .iter()
                    .zip([500., 0., 0.])
                    .all(|(a, b)| (a - b).abs() < 1e-7)
            );
            app.place_plate(ray);
            assert_eq!(app.plate_draft.points(), &[point]);
        }
        let edges = element_edges(&app.loaded.as_ref().unwrap().snapshot, &id).unwrap();
        assert_eq!(edges.len(), 9);
        let view = crate::camera::Camera::new([5500., 5400., 0.], 2000., 1.)
            .unwrap()
            .view(1.)
            .unwrap();
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 800.));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                super::draw_selection(ui.painter(), rect, &view, [0.; 3], &edges, None);
            },
        );
        let lines = output
            .shapes
            .iter()
            .filter_map(|s| match s.shape {
                egui::Shape::LineSegment { points, .. } => Some(points),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(lines.len(), 9);
        // The absent fourth corner of the triangle must never become a highlight endpoint.
        let [x, y, _] = view.project([6000., 5800., 0.]);
        let phantom = egui::pos2((x + 1.) * 400., (1. - y) * 400.);
        assert!(lines.iter().flatten().all(|p| p.distance(phantom) > 1.));
        output.drop_without_applying_deltas();
        drop(app);
        assert!(root.is_absolute() && root.file_name().is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plate_cursor_snaps_follow_pixels_switches_and_the_real_exported_geometry() {
        use beamcraft_engine::query::pick::SnapKind;
        let mut app =
            headless().expect("a native/software adapter is required for snap acceptance");
        let cli = workspace_cli();
        assert!(cli.is_file(), "build beamcraft-cli before snap acceptance");
        let root = std::env::temp_dir().join(format!(
            "bc-snaps-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let run = |command: &str, args: &[&str]| {
            let out = std::process::Command::new(&cli)
                .args([command, "--store", root.to_str().unwrap()])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            beamcraft_json::decode(&out.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        run(
            "create-grid",
            &[
                "--name",
                "G",
                "--u-expression",
                "0 1000",
                "--v-expression",
                "0 2000",
            ],
        );
        run(
            "create-plate",
            &[
                "--width",
                "1000",
                "--length",
                "800",
                "--thickness",
                "10",
                "--translation",
                "3000,0,0",
            ],
        );
        let profile = run(
            "define-profile",
            &[
                "--family", "i_shape", "--h", "200", "--b", "100", "--tw", "6", "--tf", "10",
                "--r", "0",
            ],
        );
        let profile = profile
            .get("definition")
            .unwrap()
            .get("digest")
            .unwrap()
            .string()
            .unwrap();
        run(
            "create-member",
            &[
                "--start",
                "0,4000,0",
                "--end",
                "3000,4000,0",
                "--profile-digest",
                profile,
                "--section-plane-offset",
                "350",
            ],
        );
        app.source.store = root.clone();
        let reload = crate::source::refresh_store(&root, &crate::source::Known::default(), None);
        assert!(
            reload
                .grids
                .as_ref()
                .is_ok_and(|scene| scene.member_axes.len() == 1)
        );
        deliver(&mut app, reload);
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        app.set_bench(super::workbench::Bench::Plate);
        let only = |app: &mut App, kind| {
            for k in SnapKind::ALL {
                app.selection.set_snap(k, k == kind);
            }
        };
        let ray_at = |app: &App, point: [f64; 3], pixels: f32| {
            let origin = app.loaded.as_ref().unwrap().summary.origin_mm;
            let local = std::array::from_fn(|i| (point[i] - origin[i]) as f32);
            let view = app
                .views
                .active_pane()
                .unwrap()
                .camera
                .view(app.aspect())
                .unwrap();
            let [x, y, _] = view.project(local);
            let ndc = [
                x + pixels * 2.0 / (app.views.active_pane().unwrap().body.height() * app.aspect()),
                y,
            ];
            crate::edit::ray_through(&view, ndc, origin).unwrap()
        };
        // All defaults enabled: a closer grid line must not steal the crossing.
        for zoom in [0.0, 0.7, -0.7] {
            app.views
                .active_pane_mut()
                .unwrap()
                .camera
                .navigate([0.0; 2], [0.0; 2], zoom)
                .unwrap();
            let ray = ray_at(&app, [1000.0, 2000.0, 0.0], 3.0);
            assert_eq!(
                app.creation_hit(ray, true).unwrap(),
                ([1000., 2000., 0.], Some(SnapKind::GridIntersection))
            );
            app.plate_draft.clear();
            app.place_plate(ray);
            assert_eq!(app.plate_draft.points(), &[[1000., 2000., 0.]]);
        }
        app.plate_draft.clear();
        only(&mut app, SnapKind::GridIntersection);
        let ray = ray_at(&app, [1000., 2000., 0.], 3.0);
        app.set_grids_shown(false);
        assert!(app.creation_hit(ray, true).unwrap().1.is_none());
        app.set_grids_shown(true);
        app.selection.set_snap(SnapKind::GridIntersection, false);
        assert!(app.creation_hit(ray, true).unwrap().1.is_none());
        app.selection.set_snap(SnapKind::GridIntersection, true);
        // Source switches do not enable a point kind. In particular, grid ON cannot
        // resurrect nearest points when the hourglass switch is OFF.
        let previous_camera = app.views.active_pane().unwrap().camera;
        let origin = app.loaded.as_ref().unwrap().summary.origin_mm;
        let target = std::array::from_fn(|i| ([0., 611., 0.][i] - origin[i]) as f32);
        let aspect = app.aspect();
        app.views
            .active_pane_mut()
            .unwrap()
            .camera
            .fit(target, 1500., aspect)
            .unwrap();
        for k in SnapKind::ALL {
            app.selection.set_snap(k, true);
        }
        for reference in [false, true] {
            for geometry in [false, true] {
                for grids in [false, true] {
                    for nearest in [false, true] {
                        app.selection.snap_reference = reference;
                        app.selection.snap_geometry = geometry;
                        app.selection.snap_grids = grids;
                        app.selection.snap_nearest = nearest;
                        let ray = ray_at(&app, [0., 611., 0.], 0.0);
                        let (_, kind) = app.creation_hit(ray, true).unwrap();
                        assert_eq!(
                            kind,
                            if reference && grids && nearest {
                                Some(SnapKind::GridLine)
                            } else {
                                None
                            },
                            "reference={reference} geometry={geometry} grids={grids} nearest={nearest}"
                        );
                        app.grid_line.click = Some(false);
                        // A grid line takes the very point the other tools take.
                        let near = ray_at(&app, [0., 611., 0.], 3.0);
                        let ([x, y, _], _) = app.creation_hit(near, false).unwrap();
                        app.place_grid_line(near);
                        assert_eq!(app.grid_line.points[0], [x.to_string(), y.to_string()]);
                        assert_eq!(x == 0.0, reference && grids && nearest, "{x}");
                    }
                }
            }
        }
        app.views.active_pane_mut().unwrap().camera = previous_camera;
        app.grid_line.click = None;
        app.selection.snap_reference = true;
        app.selection.snap_geometry = true;
        app.selection.snap_grids = true;
        app.selection.snap_nearest = true;
        only(&mut app, SnapKind::GridIntersection);
        let far = ray_at(&app, [1000., 2000., 0.], 18.0);
        assert!(app.creation_hit(far, true).unwrap().1.is_none());
        for (kind, p) in [
            (SnapKind::Midpoint, [3500., 0., 0.]),
            (SnapKind::Vertex, [3000., 0., 0.]),
            (SnapKind::Edge, [3600., 0., 0.]),
            (SnapKind::Center, [1500., 4000., 0.]),
            (SnapKind::AxisEnd, [0., 4000., 0.]),
        ] {
            only(&mut app, kind);
            let ray = ray_at(&app, p, 0.0);
            let (point, snap) = app.creation_hit(ray, true).unwrap();
            assert_eq!(snap, Some(kind));
            assert!(
                point.iter().zip(p).all(|(a, b)| (a - b).abs() < 0.01),
                "{kind:?}: {point:?}"
            );
        }
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
        assert!(app.job.is_none());
        // Every clicked vertex is exactly a grid intersection and Finish publishes those points.
        only(&mut app, SnapKind::GridIntersection);
        for p in [
            [0., 0., 0.],
            [1000., 0., 0.],
            [1000., 2000., 0.],
            [0., 2000., 0.],
        ] {
            let ray = ray_at(&app, p, 2.0);
            app.place_plate(ray);
        }
        assert_eq!(app.plate_draft.points().len(), 4);
        app.finish_plate();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.job.is_some() && std::time::Instant::now() < deadline {
            app.poll_commit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.job.is_none() && app.last_commit_ok,
            "{:?}",
            app.tool_note
        );
        let inspected = run("inspect-elements", &[]);
        assert!(
            inspected
                .get("plates")
                .unwrap()
                .array()
                .unwrap()
                .iter()
                .any(|plate| {
                    plate
                        .get("quantities")
                        .unwrap()
                        .get("volume")
                        .unwrap()
                        .get("mm3")
                        .unwrap()
                        .float()
                        .unwrap()
                        == 20_000_000.
                })
        );
        drop(app);
        assert!(root.is_absolute() && root.file_name().is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn review_triangle_and_rectangle_finish_with_right_or_wheel_click_and_drags_do_not_finish() {
        use crate::tools::{Created, ToolError};
        let mut app = headless().expect("software/native graphics required for input acceptance");
        let cli = workspace_cli();
        assert!(cli.is_file());
        let root = std::env::temp_dir().join(format!(
            "bc-finish-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        app.source.store = root.clone();
        app.loaded = None;
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(600.0, 600.0));
        let view = crate::camera::Camera::new([0.0; 3], 10_000.0, 1.0)
            .unwrap()
            .view(1.0)
            .unwrap();
        for kind in beamcraft_engine::query::pick::SnapKind::ALL {
            app.selection.set_snap(kind, false);
        }
        let frame = |app: &mut App, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                    app.finish_creation_gesture(&response, &view);
                },
            );
            output.drop_without_applying_deltas();
        };
        let event = |button, pos, pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut count = 0;
        for (vertices, button, near_first) in [
            (3, egui::PointerButton::Secondary, false),
            (3, egui::PointerButton::Middle, false),
            (4, egui::PointerButton::Secondary, false),
            (4, egui::PointerButton::Middle, false),
            (3, egui::PointerButton::Primary, true),
        ] {
            app.set_bench(super::workbench::Bench::Plate);
            let mut points = if vertices == 3 {
                vec![[0.0, 0.0, 0.0], [4000.0, 0.0, 0.0], [0.0, 3000.0, 0.0]]
            } else {
                vec![
                    [0.0, 0.0, 0.0],
                    [4000.0, 0.0, 0.0],
                    [4000.0, 3000.0, 0.0],
                    [0.0, 3000.0, 0.0],
                ]
            };
            if button == egui::PointerButton::Secondary {
                points.reverse();
            }
            for p in points {
                app.plate_draft.push(p).unwrap();
            }
            let pos = if near_first {
                rect.center() + egui::vec2(8.0, 0.0)
            } else {
                rect.center() + egui::vec2(100.0, 100.0)
            };
            frame(&mut app, vec![egui::Event::PointerMoved(pos)]);
            frame(&mut app, vec![event(button, pos, true)]);
            frame(&mut app, vec![event(button, pos, false)]);
            assert!(
                app.job.is_some(),
                "{vertices} vertices, {button:?} must save: {:?}",
                app.tool_note
            );
            assert_eq!(app.plate_draft.points().len(), vertices);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while app.job.is_some() && std::time::Instant::now() < deadline {
                app.poll_commit();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(
                app.last_commit_ok && app.job.is_none(),
                "{:?}",
                app.tool_note
            );
            count += 1;
        }
        let output = std::process::Command::new(&cli)
            .args(["inspect-elements", "--store", root.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success());
        let inspected =
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
        assert_eq!(
            inspected.get("plates").unwrap().array().unwrap().len(),
            count
        );
        app.set_bench(super::workbench::Bench::Plate);
        for p in [[0.0, 0.0, 0.0], [4000.0, 0.0, 0.0], [0.0, 3000.0, 0.0]] {
            app.plate_draft.push(p).unwrap();
        }
        let a = rect.center();
        let b = a + egui::vec2(80.0, 20.0);
        frame(&mut app, vec![egui::Event::PointerMoved(a)]);
        frame(&mut app, vec![event(egui::PointerButton::Middle, a, true)]);
        frame(&mut app, vec![egui::Event::PointerMoved(b)]);
        frame(&mut app, vec![event(egui::PointerButton::Middle, b, false)]);
        assert!(app.job.is_none(), "panning must not finish the contour");
        assert_eq!(app.plate_draft.points().len(), 3);
        // Tool changes may not discard the draft/evidence while saving.
        app.tools.plate.contour = app.plate_draft.contour(None).unwrap();
        app.tools.preview(&app.source.store).unwrap();
        let (_tx, rx) = std::sync::mpsc::channel::<Result<Created, ToolError>>();
        app.job = Some(rx);
        app.set_bench(super::workbench::Bench::Select);
        assert_eq!(app.bench, super::workbench::Bench::Plate);
        assert!(app.tools.staged().is_some());
        assert_eq!(app.plate_draft.points().len(), 3);
        app.job = None;
        // A failed point resolution must discard both visible preview and its cache.
        app.tools.plane =
            Some(beamcraft_engine::work_plane::WorkPlane::parallel("xy", 1e9).unwrap());
        app.beam.click([0.0; 3]);
        app.beam_hover = Some([1.0; 3]);
        app.ghost_end = Some([1; 3]);
        // A level look over the top of the model meets neither it nor any plane.
        let mut level = crate::camera::Camera::new([0.0; 3], 100_000.0, 1.0).unwrap();
        level.navigate([0.0, -0.85], [0.0; 2], 0.0).unwrap();
        let snaps = app.selection.clone();
        for kind in beamcraft_engine::query::pick::SnapKind::ALL {
            app.selection.set_snap(kind, false);
        }
        app.update_ghost(&level.view(1.0).unwrap(), [0.0, 0.9]);
        app.selection = snaps;
        assert!(app.beam_hover.is_none() && app.ghost_end.is_none());
        for button in [egui::PointerButton::Secondary, egui::PointerButton::Middle] {
            app.set_bench(super::workbench::Bench::Beam);
            app.beam.click([0.0; 3]);
            frame(&mut app, vec![egui::Event::PointerMoved(a)]);
            frame(&mut app, vec![event(button, a, true)]);
            frame(&mut app, vec![event(button, a, false)]);
            assert_eq!(app.bench, super::workbench::Bench::Select);
            assert!(app.beam.start().is_none() && app.job.is_none());
        }
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn level_choices_go_by_height_with_rounded_elevations() {
        let levels: Vec<(String, String, f64)> = [
            ("a", "Level 1", 0.0),
            ("b", "Level 3", 3000.0),
            ("c", "Level 2", 1_500.000_04),
        ]
        .map(|(id, name, z)| (id.to_owned(), name.to_owned(), z))
        .to_vec();
        let labels: Vec<String> = super::highest_first(&levels)
            .into_iter()
            .map(|(id, _, _)| super::level_choice_label(id, &levels))
            .collect();
        assert_eq!(
            labels,
            ["Level 3 · 3000 mm", "Level 2 · 1500 mm", "Level 1 · 0 mm"]
        );
    }

    #[test]
    fn review_duplicate_choices_have_distinct_labels_without_changing_unique_labels() {
        let levels: Vec<(String, String, f64)> = vec![
            (
                "01990000-0000-7000-8000-000000000001".into(),
                "Floor".into(),
                3000.0,
            ),
            (
                "01990000-0000-7000-8000-000000000002".into(),
                "Floor".into(),
                3000.0,
            ),
        ];
        assert_ne!(
            super::level_choice_label(&levels[0].0, &levels),
            super::level_choice_label(&levels[1].0, &levels)
        );
        let choices = vec![
            crate::tools::Choice {
                digest: "a000000000000001".into(),
                label: "Steel (0001)".into(),
                rect_mm: None,
            },
            crate::tools::Choice {
                digest: "b000000000000001".into(),
                label: "Steel (0002)".into(),
                rect_mm: None,
            },
        ];
        assert_ne!(
            super::definition_choice_label(&choices[0], &choices),
            super::definition_choice_label(&choices[1], &choices)
        );
        assert_eq!(
            super::definition_choice_label(&choices[0], &choices[..1]),
            "Steel"
        );
    }

    #[test]
    fn an_environment_profile_draws_the_ghost_before_the_first_member() {
        // #840: a new project offers its environment's profiles by name; none is defined in
        // the model until the first member is created. The column must still preview at once.
        let mut app = headless().expect("a native or software wgpu adapter is required");
        let digest = format!("{}H-200x200", crate::tools::BY_NAME);
        app.tools.definitions.profiles = vec![crate::tools::Choice {
            digest: digest.clone(),
            label: "H-200x200".into(),
            rect_mm: Some([200.0, 200.0]),
        }];
        app.tools.member.kind = crate::tools::MemberKind::Column;
        app.tools.member.profile = Some(digest);
        assert!(
            app.build_ghost([0.0; 3], [0.0, 0.0, 3000.0], [0.0; 3])
                .is_some(),
            "a profile the environment offers by name draws no ghost"
        );
    }

    #[test]
    fn drawn_grid_clicks_use_engine_snaps_and_cancel_without_a_command() {
        use beamcraft_engine::query::pick::SnapKind;
        use beamcraft_model::grid::{DrawnGridLine, Grid, GridFamily};
        use beamcraft_model::id::ElementId;
        let mut app = headless().expect("a native or software wgpu adapter is required");
        deliver(&mut app, refreshed(1));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let id = ElementId::parse("01990000-0000-7000-8000-000000001001").unwrap();
        app.grid_scene.query_grids = vec![Grid {
            id,
            name: "Drawn".into(),
            translation_mm: [0.0, 0.0],
            orientation_zw: [0.0, 1.0],
            u: GridFamily::Drawn(vec![DrawnGridLine {
                axis_id: ElementId::parse("01990000-0000-7000-8000-000000001002").unwrap(),
                label: "D1".into(),
                start_mm: [0.0, 0.0],
                end_mm: [3000.0, 4000.0],
            }]),
            v: GridFamily::Drawn(vec![DrawnGridLine {
                axis_id: ElementId::parse("01990000-0000-7000-8000-000000001003").unwrap(),
                label: "D2".into(),
                start_mm: [3000.0, 0.0],
                end_mm: [0.0, 4000.0],
            }]),
        }];
        for kind in SnapKind::ALL {
            app.selection
                .set_snap(kind, kind == SnapKind::GridIntersection);
        }
        let origin = app.view_origin();
        app.views.active_pane_mut().unwrap().camera = crate::camera::Camera::aligned_to(
            beamcraft_engine::work_plane::WorkPlane::new(
                [1500.0, 2000.0, 0.0],
                [1., 0., 0.],
                [0., 1., 0.],
            )
            .unwrap(),
            origin,
            1000.0,
            8000.0,
        )
        .unwrap();
        let ray = crate::edit::Ray {
            origin: [1503.0, 2002.0, 1000.0],
            direction: [0.0, 0.0, -1.0],
        };
        app.grid_line.click = Some(false);
        app.place_grid_line(ray);
        assert_eq!(app.grid_line.points[0], ["1500", "2000"]);
        assert_eq!(app.grid_line.click, Some(true));
        app.set_grids_shown(false);
        app.place_grid_line(ray);
        assert_eq!(app.grid_line.points[1], ["1503", "2002"]);
        assert_eq!(app.grid_line.click, None);
        // The end point is all a drawn line needs: it is saved at once.
        assert!(app.grid_job.is_some() || app.grid_note.is_some());
        app.grid_job = None;
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
        app.grid_line.click = Some(false);
        app.set_bench(super::workbench::Bench::Select);
        assert!(app.grid_line.click.is_none());
        assert!(app.grid_job.is_none());
    }

    #[test]
    fn a_move_destination_on_a_grid_line_does_not_open_grid_properties() {
        let mut app = headless().expect("a graphics adapter is required");
        deliver(&mut app, refreshed(1));
        let centre = [1500.0, 2000.0, 0.0];
        let origin = app.view_origin();
        let camera = crate::camera::Camera::aligned_to(
            beamcraft_engine::work_plane::WorkPlane::new(centre, [1., 0., 0.], [0., 1., 0.])
                .unwrap(),
            origin,
            8000.0,
            8000.0,
        )
        .unwrap();
        app.views.active_pane_mut().unwrap().camera = camera;
        let key = app.views.active_pane().unwrap().key;
        let view = camera.view(1.0).unwrap();
        app.set_grids_shown(true);
        app.selection
            .set(beamcraft_engine::query::pick::SelectionClass::Grids, true);
        app.grid_scene.lines = vec![
            crate::grid::GridLine {
                label: "A".into(),
                points: [[1500., 0., 0.], [1500., 4000., 0.]],
            },
            crate::grid::GridLine {
                label: "1".into(),
                points: [[0., 2000., 0.], [3000., 2000., 0.]],
            },
        ];
        app.grid_scene.grids = vec![crate::grid::GridProperties {
            id: "01990000-0000-7000-8000-000000001001".into(),
            form: crate::grid::GridForm::default(),
            editable: true,
            lines: 0..2,
        }];
        let plate = crate::edit::PlateContour {
            points: vec![[0., 0., 0.], [100., 0., 0.], [100., 100., 0.]],
            corners: Vec::new(),
            translation_mm: [0.; 3],
            orientation_xyzw: [0., 0., 0., 1.],
        };
        select_plate_for_grip_test(&mut app, plate);
        app.arm_two_point(crate::edit::EditKind::Move);
        app.accept_two_point([0.0; 3]);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(720.0));
        let click = crate::grid::project(centre, rect, &view, origin).unwrap();
        assert!(
            app.grid_scene
                .hit_test(rect, &view, origin, click, None)
                .is_some()
        );
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                    app.pane_input(
                        ui,
                        &super::work_area::PaneDraw {
                            key,
                            response,
                            view,
                        },
                    );
                },
            )
            .drop_without_applying_deltas();
        };
        let button = |pressed| egui::Event::PointerButton {
            pos: click,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, Vec::new());
        frame(
            &mut app,
            vec![egui::Event::PointerMoved(click), button(true)],
        );
        frame(&mut app, vec![button(false)]);
        assert!(app.grid_edit.is_none());
        assert!(
            app.two_point.is_none(),
            "the click was used as the destination"
        );
        assert!(
            app.edit_job.is_some(),
            "the part move was dispatched: {:?}",
            app.edit_note
        );
    }

    #[test]
    fn grid_tool_opens_its_form_and_cancel_keeps_the_snapshot() {
        let Some(mut app) = headless() else { return };
        app.ribbon_tab = super::workbench::RibbonTab::Manage;
        deliver(&mut app, refreshed(2));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        app.beam_mode = true;
        app.beam.click([100.0, 200.0, 0.0]);
        app.ghost_end = Some([100, 200, 0]);
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let mut draw = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.selection_shortcuts(ui.ctx());
                    app.header(ui);
                    app.ribbon(ui);
                    app.inspector(ui);
                    egui::CentralPanel::default().show(ui, |_| {});
                },
            );
            // Only layout and input are inspected; this test does not upload textures.
            output.textures_delta.clear();
            output
        };
        let position = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} was not drawn"))
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let first = draw(Vec::new());
        let form = draw(click(position(&first, "Rectangular grid")));
        position(&form, "Create grid");
        assert!(!form.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Show grids")));
        draw(click(position(&form, "Cancel")));
        let cancelled = draw(Vec::new());
        // Back on the selection's properties: no form of the grid tool is left.
        assert!(!cancelled.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Create grid")));
        assert_eq!(app.bench, super::workbench::Bench::Select);
        assert!(app.grid_job.is_none());
        assert!(!app.beam_mode && app.beam.start().is_none() && app.ghost_end.is_none());
        assert!(app.grids_shown());
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
    }

    #[test]
    fn the_dense_switches_keep_upstream_selection_and_snap_behavior() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let draw = |app: &mut App, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.status_bar(ui),
            );
            let rects: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(24.0, 24.0) => {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .collect();
            // Snapping is set by its switches alone, and the window opens Details elsewhere.
            for gone in ["Snap", "Details"] {
                assert!(!output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == gone)
                }));
            }
            let mut scopes: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.rect.size() == egui::Vec2::splat(20.0) => {
                        Some(rect.rect.center())
                    }
                    _ => None,
                })
                .collect();
            scopes.sort_by(|a, b| a.x.total_cmp(&b.x));
            output.drop_without_applying_deltas();
            (rects, scopes)
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let (rects, scopes) = draw(&mut app, vec![]);
        assert_eq!(rects.len(), 35);
        assert_eq!(scopes.len(), 2);
        draw(&mut app, click(scopes[1]));
        assert!(app.selection.assembly_select_mode());
        draw(&mut app, click(scopes[0]));
        assert!(!app.selection.assembly_select_mode());
        draw(&mut app, click(rects[2].center()));
        draw(&mut app, click(rects[7].center()));
        use beamcraft_engine::query::pick::{SelectionClass, SnapKind};
        assert_eq!(
            app.selection.filter().off_classes(),
            vec![SelectionClass::Parts, SelectionClass::Grids]
        );
        draw(&mut app, click(rects[20].center()));
        assert!(!app.selection.snap_on(SnapKind::GridIntersection));
        assert!(app.selection.snap_on(SnapKind::Intersection));
        draw(&mut app, click(rects[21].center()));
        assert!(!app.selection.snap_on(SnapKind::Intersection));
        draw(&mut app, click(rects[22].center())); // one endpoint type, three source families
        for kind in [SnapKind::Vertex, SnapKind::AxisEnd, SnapKind::GridEnd] {
            assert!(!app.selection.snap_on(kind));
        }
        draw(&mut app, click(rects[22].center()));
        // Toolbar source gates and point kinds retain independent state.
        draw(&mut app, click(rects[25].center())); // nearest/hourglass
        assert!(!app.selection.snap_nearest);
        assert!(app.selection.snap_grids);
        assert!(!app.selection.snap_kinds().contains(&SnapKind::GridLine));
        draw(&mut app, click(rects[30].center())); // grid source
        assert!(!app.selection.snap_grids);
        assert!(!app.selection.snap_nearest);
        // The construction source (T02) waits, disabled: the window does not show
        // construction objects yet, and only what is seen may be snapped to.
        draw(&mut app, click(rects[31].center()));
        assert!(app.selection.snap_construction);
        draw(&mut app, click(rects[33].center())); // reference master
        draw(&mut app, click(rects[34].center())); // physical master
        assert!(!app.selection.snap_reference && !app.selection.snap_geometry);
        // Only the waiting construction kinds remain, and no construction object reaches the
        // window's snap context.
        assert!(app.selection.snap_kinds().iter().all(|kind| matches!(
            kind,
            SnapKind::ConstructionPoint
                | SnapKind::ConstructionEnd
                | SnapKind::ConstructionLine
                | SnapKind::ConstructionCenter
                | SnapKind::ConstructionCircle
                | SnapKind::ConstructionPlane
        )));
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
    }

    #[test]
    fn ctrl_1_to_5_and_the_ribbon_switch_render_modes_without_touching_the_scene() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let draw = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.render_mode_shortcuts(ui.ctx());
                    app.header(ui);
                    app.ribbon(ui);
                },
            );
            output.textures_delta.clear();
            output
        };
        // egui tracks modifiers only through ModifiersChanged, as winit delivers them.
        let press = |key, ctrl| {
            let modifiers = if ctrl {
                egui::Modifiers::CTRL
            } else {
                egui::Modifiers::NONE
            };
            vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ]
        };
        let position = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} was not drawn"))
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        // A bare digit never switches a mode; Ctrl+1 to Ctrl+5 do, in order.
        draw(&mut app, press(egui::Key::Num1, false));
        assert_eq!(app.active_mode(), RenderMode::Shaded);
        for (key, expected) in [
            (egui::Key::Num1, RenderMode::Wireframe),
            (egui::Key::Num2, RenderMode::Transparent),
            (egui::Key::Num3, RenderMode::Grey),
            (egui::Key::Num4, RenderMode::Shaded),
            (egui::Key::Num5, RenderMode::SelectedOnly),
        ] {
            draw(&mut app, press(key, true));
            assert_eq!(app.active_mode(), expected, "{key:?}");
        }
        assert_eq!(
            app.loaded.as_ref().unwrap().snapshot.token(),
            &token,
            "a mode switch never reloads the scene"
        );
        // A remapped binding replaces the default one; the other modes keep theirs.
        app.shortcuts
            .set(
                RenderMode::Wireframe,
                crate::shortcuts::Binding::parse("Ctrl+7").unwrap(),
            )
            .unwrap();
        draw(&mut app, press(egui::Key::Num1, true));
        assert_eq!(app.active_mode(), RenderMode::SelectedOnly);
        draw(&mut app, press(egui::Key::Num7, true));
        assert_eq!(app.active_mode(), RenderMode::Wireframe);
        // The View tab's Visual style dropdown sets the same state a key press does.
        let first = draw(&mut app, Vec::new());
        draw(&mut app, click(position(&first, "View")));
        let view_tab = draw(&mut app, Vec::new());
        draw(&mut app, click(position(&view_tab, "Visual style")));
        let menu = draw(&mut app, Vec::new());
        draw(&mut app, click(position(&menu, "Transparent")));
        assert_eq!(app.active_mode(), RenderMode::Transparent);
    }

    #[test]
    fn a_rejected_grid_framing_keeps_the_old_scene_and_its_guides_together() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        // Only a default view still waiting for its first framing fits a new scene.
        app.views.active_pane_mut().unwrap().framed = None;
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let old_guides = app.grid_scene.clone();
        let mut next = refreshed(3);
        next.grids = Ok(crate::grid::GridScene {
            lines: vec![crate::grid::GridLine {
                label: "A".into(),
                points: [[-1e7, 0.0, 0.0], [1e7, 0.0, 0.0]],
            }],
            ..Default::default()
        });
        deliver(&mut app, next);
        assert!(app.error.is_some());
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
        assert_eq!(app.grid_scene, old_guides);
    }

    #[test]
    fn a_new_grid_never_inherits_the_limits_of_the_grid_selected_before() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(1));
        let id = "01990000-0000-7000-8000-000000000001";
        let mut big = crate::grid::GridForm::default();
        big.u.expression = "0 8*6000".into();
        big.v.span = ["2000".into(), "50000".into()];
        app.grid_scene = crate::grid::GridScene {
            grids: vec![crate::grid::GridProperties {
                id: id.into(),
                form: big.clone(),
                editable: true,
                lines: 0..0,
            }],
            ..Default::default()
        };
        app.select_grid(id);
        assert_eq!(app.grid_form, big, "the selected grid fills the form");
        // A click on empty space ends the selection, then the Grid tool opens for a new grid.
        app.start_select(crate::edit::Ray {
            origin: [0.0, 0.0, 1e6],
            direction: [0.0, 0.0, -1.0],
        });
        app.set_bench(super::workbench::Bench::Grid);
        assert!(app.grid_edit.is_none());
        assert_eq!(app.grid_form, crate::grid::GridForm::default());
    }

    #[test]
    fn selected_grid_properties_reset_and_reject_stale_edits_without_writing() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(1));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let id = "01990000-0000-7000-8000-000000000001";
        let form = crate::grid::GridForm::default();
        app.grid_scene = crate::grid::GridScene {
            lines: vec![crate::grid::GridLine {
                label: "1".into(),
                points: [[0.0, -2000.0, 0.0], [0.0, 12000.0, 0.0]],
            }],
            grids: vec![crate::grid::GridProperties {
                id: id.into(),
                form: form.clone(),
                editable: true,
                lines: 0..1,
            }],
            ..Default::default()
        };
        app.select_grid(id);
        assert_eq!(app.bench, super::workbench::Bench::Select);
        assert!(app.editor.selected().is_none());
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let draw = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.selection_shortcuts(ui.ctx());
                    app.header(ui);
                    app.ribbon(ui);
                    app.inspector(ui);
                    egui::CentralPanel::default().show(ui, |_| {});
                },
            );
            output.textures_delta.clear();
            output
        };
        let position = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} was not drawn"))
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        draw(&mut app, Vec::new());
        app.grid_form.name = "Unapplied name".into();
        let edited = draw(&mut app, Vec::new());
        // The grid's own type row heads its panel.
        position(&edited, "Grid");
        // An existing grid is deleted from its panel too, not only with the Delete key.
        position(&edited, "Delete grid");
        // A regular grid opens in its own tools: no switch to the drawn-grid line tools, which
        // the engine refuses on a regular grid.
        for removed in [
            "Fit grid extents",
            "Reload properties",
            "Show grids",
            "Line tools",
            "Drawn grid",
        ] {
            assert!(!edited.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == removed)));
        }
        draw(&mut app, click(position(&edited, "Cancel")));
        assert!(app.grid_edit.is_none());
        app.select_grid(id);
        assert_eq!(app.grid_form, form);
        app.grid_form.name = "My draft".into();
        app.grid_scene.grids[0].form.name = "External change".into();
        app.sync_grid_selection();
        let stale = draw(&mut app, Vec::new());
        // The status bar takes it from here: the panel itself shows no message.
        assert!(
            app.panel_problem
                .as_deref()
                .is_some_and(|text| text.contains("changed while you were editing"))
        );
        draw(&mut app, click(position(&stale, "Apply changes")));
        assert!(app.grid_job.is_none());
        assert_eq!(app.grid_form.name, "My draft");
        app.select_grid(id);
        assert_eq!(app.grid_form.name, "External change");
        // Delete edits text while a field has focus, and deletes the grid otherwise.
        let current = draw(&mut app, Vec::new());
        // The field sits in the value cell, right of its label.
        let name_input = position(&current, "Name") + egui::vec2(crate::kit::LABEL_WIDTH, 0.0);
        draw(&mut app, click(name_input));
        let key = |pressed| egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        draw(&mut app, vec![key(true)]);
        assert!(app.edit_job.is_none());
        ctx.memory_mut(|memory| {
            if let Some(focused) = memory.focused() {
                memory.surrender_focus(focused);
            }
        });
        draw(&mut app, vec![key(false)]);
        draw(&mut app, vec![key(true)]);
        assert!(app.edit_job.is_some());
        assert_eq!(app.editor.selected().unwrap().id, id);
        app.grid_scene.grids.clear();
        app.sync_grid_selection();
        assert!(app.grid_edit.is_none());
        assert!(app.grid_job.is_none());
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
    }

    #[test]
    fn inspector_can_be_widened_and_narrowed_without_editing_the_model() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(1));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let draw = |app: &mut App, events| {
            let mut viewport = egui::Rect::NOTHING;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.inspector(ui);
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| viewport = ui.max_rect());
                },
            );
            output.textures_delta.clear();
            viewport
        };
        let pointer = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(&mut app, Vec::new());
        let initial = draw(&mut app, Vec::new());
        let mut current = initial;
        for delta in [-180.0, 120.0] {
            let start = egui::pos2(current.right(), 400.0);
            let end = start + egui::vec2(delta, 0.0);
            draw(
                &mut app,
                vec![egui::Event::PointerMoved(start), pointer(start, true)],
            );
            draw(&mut app, vec![egui::Event::PointerMoved(end)]);
            draw(&mut app, vec![pointer(end, false)]);
            let next = draw(&mut app, Vec::new());
            assert!(
                (next.right() - current.right() - delta).abs() < 3.0,
                "{current:?} -> {next:?}"
            );
            current = next;
        }
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
        assert!(!app.other_command_running());
    }

    #[test]
    fn ribbon_tabs_and_menu_remain_reachable_without_changing_the_model() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        for width in [760.0, 1100.0, 1600.0] {
            for tab in [
                super::workbench::RibbonTab::Steel,
                super::workbench::RibbonTab::Edit,
                super::workbench::RibbonTab::View,
                super::workbench::RibbonTab::Manage,
            ] {
                app.ribbon_tab = tab;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 900.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        app.header(ui);
                        app.ribbon(ui);
                    },
                );
                let menu = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Menu" => {
                        Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                    }
                    _ => None,
                });
                output.drop_without_applying_deltas();
                let menu = menu.unwrap();
                assert!(menu.left() >= 0.0 && menu.right() <= width && menu.bottom() < 90.0);
            }
        }
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
        assert!(!app.other_command_running());
    }

    #[test]
    fn a_lookup_that_is_given_up_is_told_to_stop() {
        let Some(mut app) = headless() else { return };
        let (_tx, rx) = std::sync::mpsc::channel();
        let cancel = app.begin_select(rx);
        assert!(!cancel.is_cancelled());
        // What Esc, an accepted edit and a newer lookup do.
        app.invalidate_select();
        assert!(cancel.is_cancelled(), "its worker process is stopped");
        assert!(app.select_job.is_none());
    }

    #[test]
    fn the_snapshot_on_screen_again_is_neither_uploaded_nor_drawn() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        let token = app.loaded.as_ref().map(|l| l.snapshot.token().clone());
        let swaps = app.stats.reloads_applied.get();
        let uploads = app.stats.uploads.get();
        deliver(&mut app, reloaded(Ok(Refreshed::Unchanged)));
        assert_eq!(
            app.loaded.as_ref().map(|l| l.snapshot.token().clone()),
            token
        );
        // Nothing was built, uploaded or swapped for the snapshot already on screen.
        assert_eq!(app.stats.reloads_applied.get(), swaps);
        assert_eq!(app.stats.uploads.get(), uploads);
        // The scene keeps no display buffer once it is on the device.
        assert!(app.loaded.is_some());
    }

    #[test]
    fn a_refreshed_scene_is_drawn_again_even_when_its_framing_is_unchanged() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        assert!(app.loaded.is_some());
        let framed = app.views.active_pane().unwrap().framed;
        let swaps = app.stats.reloads_applied.get();
        // The same bounds again, as after an edit inside them: the camera stays where the user
        // left it, and the new scene still replaces the old one.
        deliver(&mut app, refreshed(2));
        assert_eq!(app.views.active_pane().unwrap().framed, framed);
        assert_eq!(
            app.stats.reloads_applied.get(),
            swaps + 1,
            "the new scene must replace the old image"
        );
    }

    #[test]
    fn a_default_view_saved_with_its_own_target_opens_on_it() {
        // The 584 recheck on master: the window fitted the default view to its first scene even
        // when it was saved with its own target, so a view saved 10000 mm high opened about
        // 8100 mm high and orthographic; View properties, which follows the pane's live height,
        // then marked the height changed, and Apply wrote the fitted one back. A default view
        // with its own target opens on its own camera, as a double click opens any other view.
        use beamcraft_engine::views::{ModelView, Projection, orbit_plane};
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000021").unwrap();
        let plane = orbit_plane([3000.0, 0.0, 1750.0], -1.0, 0.45).unwrap();
        let mut elev = ModelView::new(id, "Elev", plane, 10_000.0);
        elev.projection = Projection::Perspective;
        elev.is_default = true;
        app.views.book.insert(elev.clone()).unwrap();
        assert_eq!(app.default_view_id(), Some(id));
        app.views.active_pane_mut().unwrap().set_view(Some(&elev));
        deliver(&mut app, refreshed(2));
        let origin = app.view_origin();
        let pane = app.views.active_pane().unwrap();
        assert!(pane.framed.is_some(), "the first scene was framed");
        assert!(
            !pane.camera.is_orthographic(),
            "the saved perspective is kept"
        );
        let (_, span) = pane.camera.frame(origin).unwrap();
        assert!(
            (span - 10_000.0).abs() < 0.5,
            "the pane shows the saved height, which View properties reads, got {span}"
        );
        // The window's own "3D View" (a derived anchor) is still fitted to its first scene:
        // a fresh window frames the whole model, as before.
        let Some(mut fresh) = headless() else { return };
        let before = fresh.views.active_pane().unwrap().camera.distance();
        deliver(&mut fresh, refreshed(2));
        let after = fresh.views.active_pane().unwrap().camera.distance();
        assert!(
            (after - before).abs() > 1.0,
            "the window's own default view is fitted to the first scene: {before} -> {after}"
        );
    }

    #[test]
    fn the_render_target_is_clamped_as_a_whole() {
        // Below the limit the viewport passes through unchanged.
        assert_eq!(target_size([1280.0, 800.0], 1.0), [1280, 800]);
        // A 5400 px window: both sides shrink by the same factor, so a circle stays a circle.
        let [w, h] = target_size([5400.0, 900.0], 1.0);
        assert_eq!(w, 4096);
        assert!((h as f32 / 900.0 - 4096.0 / 5400.0).abs() < 0.01);
        // Simulated Retina (2x) reaches the limit at half the point size.
        let [w, h] = target_size([2560.0, 1300.0], 2.0);
        assert_eq!((w, h), (4096, 2080));
        // A degenerate viewport still yields a one-pixel target.
        assert_eq!(target_size([0.0, 0.0], 1.0), [1, 1]);
    }

    #[test]
    fn a_new_revision_keeps_the_camera_where_the_user_left_it() {
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        let world_eye = |app: &App| {
            let [ox, oy, oz] = app.loaded.as_ref().unwrap().summary.origin_mm;
            let [x, y, z, _] = app
                .views
                .active_pane()
                .unwrap()
                .camera
                .view(1.6)
                .unwrap()
                .eye;
            [f64::from(x) + ox, f64::from(y) + oy, f64::from(z) + oz]
        };
        let origin = app.loaded.as_ref().unwrap().summary.origin_mm;
        let before = world_eye(&app);
        // More plates, as after inserting an element: other bounds, another display origin.
        deliver(&mut app, refreshed(6));
        assert_ne!(app.loaded.as_ref().unwrap().summary.origin_mm, origin);
        assert!(app.views.active_pane().unwrap().framed.is_some());
        let after = world_eye(&app);
        for (a, b) in before.iter().zip(after) {
            assert!(
                (a - b).abs() < 0.5,
                "the camera moved: {before:?} -> {after:?}"
            );
        }
    }

    /// A development build finds the application icon in the source tree; the coded fallback is
    /// a complete icon too, never an empty one.
    #[test]
    fn the_icon_loader_uses_the_app_icon_and_has_a_complete_fallback() {
        let icon = load_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        let fallback = super::icon();
        assert_eq!((fallback.width, fallback.height), (32, 32));
        assert_eq!(fallback.rgba.len(), 32 * 32 * 4);
    }

    /// A frame that draws the workspace panels, the inspector (with the view panel) and the work
    /// area, returning the centre of every drawn text label and every drawn rectangle with its
    /// stroke colour (the active pane's frame is stroked with the link colour).
    fn views_frame(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        labels: &mut Vec<(String, egui::Pos2)>,
        rects: &mut Vec<(egui::Rect, egui::Color32)>,
    ) {
        views_frame_with(app, ctx, events, labels, rects, true, |_| {});
    }

    /// [`views_frame`] with `over` drawn too, for areas lying over the work area, and the
    /// project browser only when `browser` is set (without it the work area reaches the left
    /// edge, under the ribbon's popups).
    fn views_frame_with(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        labels: &mut Vec<(String, egui::Pos2)>,
        rects: &mut Vec<(egui::Rect, egui::Color32)>,
        browser: bool,
        mut over: impl FnMut(&egui::Context),
    ) {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                app.ribbon(ui);
                if browser {
                    app.project_browser(ui);
                }
                app.inspector(ui);
                over(ui.ctx());
                egui::CentralPanel::default().show(ui, |ui| app.work_area(ui, false, false));
            },
        );
        for shape in &output.shapes {
            match &shape.shape {
                egui::Shape::Text(text) => labels.push((
                    text.galley.text().to_owned(),
                    text.pos + text.galley.size() / 2.0,
                )),
                egui::Shape::Rect(rect) => rects.push((rect.rect, rect.stroke.color)),
                _ => {}
            }
        }
        output.drop_without_applying_deltas();
    }

    pub(super) fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn a_failed_facts_note_is_cleared_by_the_facts_that_later_loaded() {
        use crate::source::ForeignBody;
        let Some(mut app) = headless_source() else {
            return;
        };
        // The facts read failed once: the panel says why.
        let failed = Reloaded {
            foreign: Some(Err("the source file changed while it was being read".into())),
            ..reloaded(Ok(Refreshed::Unchanged))
        };
        deliver(&mut app, failed);
        assert_eq!(
            app.foreign_note.as_deref(),
            Some("the source file changed while it was being read")
        );
        // The next refresh read the facts: the note is gone and the bodies are named.
        let pin = ViewPin::new(Sha256::digest(b"facts").unwrap(), 1);
        let snapshot =
            ViewSnapshot::build(pin, plate_scene(2, false).unwrap(), &Limits::default()).unwrap();
        let mut facts = std::collections::BTreeMap::new();
        facts.insert(
            snapshot.elements().first().unwrap().id,
            ForeignBody {
                entity: "IFCPLATE".into(),
                global_id: None,
                name: Some("Gusset".into()),
                bounds: [[0.0; 3], [120.0, 80.0, 10.0]],
            },
        );
        let loaded = Reloaded {
            foreign: Some(Ok(facts)),
            ..reloaded(Ok(Refreshed::Unchanged))
        };
        deliver(&mut app, loaded);
        assert_eq!(app.foreign_note, None);
        assert_eq!(app.foreign.len(), 1);
    }

    #[test]
    fn a_source_window_run_on_a_real_file_picks_a_body_and_names_it_from_the_reader() {
        use std::path::Path;
        use std::time::{Duration, Instant};
        // The window reads the display snapshot and body facts from the same IFC inspection.
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ifc/plate-hole.ifc");
        let Some(mut app) = headless_source_at(&fixture) else {
            return;
        };
        let settled = {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                app.poll_reload();
                if app.loaded.is_some() || Instant::now() > deadline {
                    break Instant::now() <= deadline;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        assert!(settled, "the real source refresh never delivered a scene");
        assert!(
            app.error.is_none(),
            "the real bundle was refused: {:?}",
            app.error
        );
        assert!(
            !app.foreign.is_empty(),
            "the real body facts never loaded: {:?}",
            app.foreign_note
        );
        // A click through the first body's own bounds, from above: the engine pick in this
        // process, no store behind it.
        let snapshot = Arc::clone(&app.loaded.as_ref().unwrap().snapshot);
        let picked = snapshot.elements().first().unwrap().id;
        let facts = app.foreign.get(&picked).cloned().unwrap();
        let bounds = &snapshot.elements().first().unwrap().full.world_bounds;
        // A quarter point of the bounds, not the middle: a hole can sit in the middle of a
        // plate, and a straight ray through it would fall through.
        let aim: [f64; 3] = std::array::from_fn(|axis| {
            bounds.min[axis] + (bounds.max[axis] - bounds.min[axis]) * 0.2
        });
        app.start_select(crate::edit::Ray {
            origin: [aim[0], aim[1], aim[2] + 500.0],
            direction: [0.0, 0.0, -1.0],
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.select_job.is_some() && Instant::now() < deadline {
            app.poll_select();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.select_job.is_none(), "the real pick never settled");
        let selected = app.editor.selected().unwrap();
        assert_eq!(selected.id, picked.to_string());
        assert_eq!(selected.name, facts.name.clone().unwrap());
        // The panel draws what the file itself reports for this body: its Name, IFC entity,
        // GlobalId and placed bounds, exactly as `ifc-shapes` listed them.
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| app.inspector(ui),
        );
        let mut output = output;
        output.textures_delta.clear();
        let drawn_with = |needle: &str| {
            output
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains(needle)))
        };
        assert!(drawn_with(&facts.entity), "the IFC entity {}", facts.entity);
        if let Some(name) = &facts.name {
            assert!(drawn_with(name), "the product name {name}");
        }
        if let Some(global_id) = &facts.global_id {
            assert!(drawn_with(global_id), "the GlobalId {global_id}");
        }
        let max = facts.bounds[1];
        assert!(
            drawn_with(&format!("({:.1}, {:.1}, {:.1}) mm", max[0], max[1], max[2])),
            "the placed bounds"
        );
        assert!(drawn_with("Read-only"));
        output.drop_without_applying_deltas();
        // Nothing was written beside the file, and no store was touched.
        assert!(app.source.read_only());
    }

    /// A window on the received IFC file `file`, refreshes driven by the real `cli`, on a
    /// scratch configuration. `None` on a machine without a usable GPU adapter, like
    /// [`headless`].
    fn headless_source_at(file: &Path) -> Option<App> {
        let gpu = match pollster::block_on(Gpu::headless()) {
            Ok(gpu) => gpu,
            Err(Error::NoAdapter) => {
                eprintln!("SKIP window test: no native wgpu adapter");
                return None;
            }
            Err(e) => panic!("adapter or device failed: {e}"),
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer =
            egui_wgpu::Renderer::new(&gpu.device, format, egui_wgpu::RendererOptions::default());
        let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        cc.wgpu_render_state = Some(egui_wgpu::RenderState {
            adapter: gpu.adapter,
            available_adapters: Vec::new(),
            instance: wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle()),
            device: gpu.device,
            queue: gpu.queue,
            target_format: format,
            renderer: std::sync::Arc::new(egui::mutex::RwLock::new(renderer)),
        });
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch =
            std::env::temp_dir().join(format!("bc-source-real-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&scratch).unwrap();
        let source = Source {
            store: file.to_path_buf(),
            ifc_source: Some(file.to_path_buf()),
            workspace: None,
            published: None,
            samples: None,
            actor: None,
            environment: None,
            author: None,
            config_dir: Some(scratch),
        };
        let stats = Arc::new(crate::stats::Stats::default());
        Some(App::new(&cc, source, stats).unwrap())
    }

    #[test]
    fn a_click_picks_a_body_and_names_it_from_the_file_s_facts() {
        use crate::source::ForeignBody;
        use std::collections::BTreeMap;
        let Some(mut app) = headless_source() else {
            return;
        };
        let pin = ViewPin::new(Sha256::digest(b"source-file").unwrap(), 1);
        let snapshot = Arc::new(
            ViewSnapshot::build(pin, plate_scene(3, false).unwrap(), &Limits::default()).unwrap(),
        );
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        let picked = snapshot.elements().first().unwrap().id;
        let mut facts = BTreeMap::new();
        facts.insert(
            picked,
            ForeignBody {
                entity: "IFCPLATE".into(),
                global_id: None,
                name: Some("Gusset".into()),
                bounds: [[0.0, 0.0, 0.0], [120.0, 80.0, 10.0]],
            },
        );
        app.foreign = Arc::new(facts);
        // A click through the first body's own bounds, from above.
        let bounds = &snapshot.elements().first().unwrap().full.world_bounds;
        // A quarter point of the bounds, not the middle: a hole can sit in the middle of a
        // plate, and a straight ray through it would fall through.
        let aim: [f64; 3] = std::array::from_fn(|axis| {
            bounds.min[axis] + (bounds.max[axis] - bounds.min[axis]) * 0.2
        });
        app.start_select(crate::edit::Ray {
            origin: [aim[0], aim[1], aim[2] + 500.0],
            direction: [0.0, 0.0, -1.0],
        });
        for _ in 0..200 {
            app.poll_select();
            if app.select_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.select_job.is_none(), "the pick never settled");
        let selected = app.editor.selected().unwrap();
        assert_eq!(selected.id, picked.to_string());
        assert_eq!(selected.name, "Gusset");
        assert_eq!(selected.kind, "reference");
        // The properties state stays unknown on purpose: a source file reports no editable
        // properties, and the panel shows the file's own facts instead (covered above).
        assert!(app.props.details().is_none());
    }

    #[test]
    fn a_source_window_shows_the_file_s_own_facts_read_only() {
        use crate::source::ForeignBody;
        use std::collections::BTreeMap;
        let Some(mut app) = headless_source() else {
            return;
        };
        // The scene and the facts a real refresh of a source file delivers: a snapshot, and
        // the body facts keyed by the display id of its first element.
        let pin = ViewPin::new(Sha256::digest(b"source-file").unwrap(), 1);
        let snapshot = Arc::new(
            ViewSnapshot::build(pin, plate_scene(3, false).unwrap(), &Limits::default()).unwrap(),
        );
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let uploaded =
            crate::render::Uploaded::new(&app.state.device, &app.state.queue, &scene, &app.stats)
                .unwrap();
        app.loaded = Some(super::Loaded {
            snapshot: Arc::clone(&snapshot),
            summary: scene.summary(),
            full: scene.summary(),
            uploaded,
        });
        let picked = snapshot.elements().first().unwrap().id;
        let mut facts = BTreeMap::new();
        facts.insert(
            picked,
            ForeignBody {
                entity: "IFCPLATE".into(),
                global_id: Some("1Anr5VMOX0PO8jvHqZabcd".into()),
                name: Some("Gusset".into()),
                bounds: [[0.0, 0.0, 0.0], [120.0, 80.0, 10.0]],
            },
        );
        app.foreign = Arc::new(facts);
        app.editor.select(crate::edit::ElementInfo {
            id: picked.to_string(),
            kind: "reference".into(),
            name: "Gusset".into(),
            translation_mm: [0.0; 3],
            contour: None,
        });
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| app.inspector(ui),
        );
        // Cleared before the asserts: a failing assert must not panic inside egui's
        // texture cleanup (the frame is discarded either way).
        let mut output = output;
        output.textures_delta.clear();
        let drawn = |label: &str| {
            output
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label))
        };
        let drawn_with = |needle: &str| {
            output
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains(needle)))
        };
        // What the file itself reports, under its own labels.
        assert!(drawn("Gusset"), "the product's Name");
        assert!(drawn("IFCPLATE"), "the product's IFC entity");
        assert!(drawn("1Anr5VMOX0PO8jvHqZabcd"), "the GlobalId");
        assert!(drawn("(120.0, 80.0, 10.0) mm"), "the bounds maximum");
        assert!(drawn_with("Read-only"), "the read-only statement");
        // No editable field of the store panel may appear.
        for absent in ["Thickness, mm", "Profile", "Material", "Level"] {
            assert!(
                !drawn(absent),
                "{absent} must not be drawn for a foreign body"
            );
        }
        output.drop_without_applying_deltas();
    }

    #[test]
    fn a_plan_switched_to_3d_with_ctrl_p_orbits_under_ctrl_middle_drag() {
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        let Some(mut app) = headless() else { return };
        deliver(&mut app, refreshed(2));
        // Ctrl+middle drag is the mouse mapping; macOS starts on the trackpad one.
        app.preset = Preset::Mouse;
        let id = beamcraft_model::id::Uuid7::parse("019a7bf0-0000-7000-8000-0000000000aa").unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Plan 0", WorkPlane::default(), 20_000.0))
            .unwrap();
        app.activate_view(Some(id));
        assert!(app.views.active_pane().unwrap().camera.is_aligned());
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let (mut labels, mut rects) = (Vec::new(), Vec::new());
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        app.toggle_view_plane();
        assert!(!app.views.active_pane().unwrap().camera.is_aligned());
        let body = app.views.active_pane().unwrap().body;
        let start = body.center();
        let before = app
            .views
            .active_pane()
            .unwrap()
            .camera
            .view(1.0)
            .unwrap()
            .right;
        let ctrl = egui::Modifiers::CTRL;
        let press = |pressed, pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Middle,
            pressed,
            modifiers: ctrl,
        };
        let mut frames = vec![vec![
            egui::Event::ModifiersChanged(ctrl),
            egui::Event::PointerMoved(start),
            press(true, start),
        ]];
        for step in 1..=6 {
            frames.push(vec![egui::Event::PointerMoved(
                start + egui::vec2(20.0 * step as f32, 0.0),
            )]);
        }
        frames.push(vec![press(false, start + egui::vec2(120.0, 0.0))]);
        for events in frames {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.ribbon(ui);
                    app.project_browser(ui);
                    app.inspector(ui);
                    egui::CentralPanel::default().show(ui, |ui| app.work_area(ui, false, false));
                },
            );
            output.drop_without_applying_deltas();
        }
        let pane = app.views.active_pane().unwrap();
        assert!(
            !pane.camera.is_aligned(),
            "the 3D camera was reset to the plane"
        );
        assert_ne!(
            pane.camera.view(1.0).unwrap().right,
            before,
            "the view did not turn"
        );
    }

    #[test]
    fn a_view_created_in_the_window_activates_and_never_changes_the_model() {
        use crate::views::Construction;
        let Some(mut app) = headless() else { return };
        let dir = std::env::temp_dir().join(format!("beamcraft-v12-ui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.source.store = dir.clone();
        deliver(&mut app, refreshed(2));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let spatial = app
            .views
            .active_pane()
            .unwrap()
            .camera
            .frame(app.view_origin())
            .unwrap();
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        // The ribbon's View tab offers the view commands: a real click path to the tab.
        let mut labels = Vec::new();
        let mut rects = Vec::new();
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        let tab = labels
            .iter()
            .find(|(text, _)| text == "View")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("the View tab was not drawn"));
        views_frame(&mut app, &ctx, click(tab), &mut labels, &mut rects);
        assert!(
            labels.iter().any(|(text, _)| text == "Create view"),
            "the Views group was not drawn: {labels:?}"
        );

        // A plan 3 m up: the view panel's own Apply button builds it.
        app.begin_view(Construction::PlanXy);
        app.views.form.name = "Plan +3000".into();
        app.views.form.offset = "3000".into();
        let mut create = None;
        for _ in 0..3 {
            labels.clear();
            views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
            create = labels
                .iter()
                .find(|(text, _)| text == "Apply")
                .map(|(_, pos)| *pos);
            if create.is_some() {
                break;
            }
        }
        let create = create.unwrap_or_else(|| panic!("no Apply button: {labels:?}"));
        views_frame(&mut app, &ctx, click(create), &mut labels, &mut rects);
        assert_eq!(app.views.book.len(), 2, "the Apply button did not dispatch");
        let plan = app.views.book.find("Plan +3000").unwrap().clone();
        assert_eq!(plan.plane.origin(), [0.0, 0.0, 3000.0]);
        assert_eq!(app.views.active(), Some(plan.id));
        // The created view opened as a new tab of the active group; the model's default view
        // tab was not replaced (issue 569 item 19).
        assert_eq!(app.views.panes.len(), 2);
        // The panel moves on to the created view's properties.
        assert_eq!(app.bench, super::workbench::Bench::View);
        assert_eq!(app.views.subject, crate::views::Subject::SavedView(plan.id));
        let camera = app.views.active_pane().unwrap().camera;
        assert!(camera.is_aligned() && camera.is_orthographic());
        assert_eq!(
            app.tools.plane,
            Some(plan.plane),
            "the view plane is the input frame"
        );
        assert!(crate::views::session_path(&dir).is_file());

        // Ctrl+P looks at the plane and back; the free 3D view comes back as it was.
        let before = app
            .views
            .active_pane()
            .unwrap()
            .camera
            .frame(app.view_origin())
            .unwrap();
        app.toggle_view_plane();
        app.toggle_view_plane();
        assert_eq!(
            app.views
                .active_pane()
                .unwrap()
                .camera
                .frame(app.view_origin())
                .unwrap(),
            before
        );
        app.activate_view(None);
        assert_eq!(
            app.views
                .active_pane()
                .unwrap()
                .camera
                .frame(app.view_origin())
                .unwrap(),
            spatial
        );
        assert_eq!(app.tools.plane, None);
        app.activate_view(Some(plan.id));

        // Its properties: a depth slab and a hidden kind, applied to the active view.
        app.edit_view(plan.id);
        app.views.form.depth_on = true;
        app.views.form.depth = ["500".into(), "500".into()];
        app.views.form.hidden =
            beamcraft_engine::KindFilter::SHOW_ALL.hiding(beamcraft_engine::ElementKind::Plate);
        app.submit_view();
        assert!(
            matches!(app.views.note, Some(Ok(_))),
            "{:?}",
            app.views.note
        );
        let clip = crate::views::display_clip(None, app.views.active_view()).unwrap();
        assert_eq!(clip.planes.len(), 2);
        assert_eq!(app.views.shown, app.views.active_hidden());
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);

        // The book round-trips through the sidecar, and a confirmed delete persists.
        assert_eq!(crate::views::load(&dir).unwrap().len(), 2);
        app.browser_action(super::view_panel::BrowserAction::ConfirmDelete(plan.id));
        // The created view opened as its own tab (issue 569 item 19): the delete closes that
        // tab and the default view's tab is what remains active.
        assert!(app.views.panes.iter().all(|p| p.view != Some(plan.id)));
        assert_eq!(app.views.active(), app.default_view_id());
        assert_eq!(
            crate::views::load(&dir).unwrap().len(),
            1,
            "only the default view is left"
        );
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_new_view_form_takes_the_lowest_free_name() {
        use crate::views::Construction;
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        for (n, name) in [(1_u64, "View 2"), (2, "View 3")] {
            let id = Uuid7::parse(&format!("019a7bf0-0000-7000-8000-{n:012}")).unwrap();
            let view = ModelView::new(id, name, WorkPlane::default(), 5000.0);
            app.views.book.insert(view).unwrap();
        }
        app.begin_view(Construction::PlanXy);
        assert_eq!(app.views.form.name, "View 1");
    }

    #[test]
    fn an_edit_with_several_views_selected_changes_them_all() {
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let id = |n: u64| Uuid7::parse(&format!("019a7bf0-0000-7000-8000-{n:012}")).unwrap();
        for (n, name, depth) in [
            (1, "Grid 1", 1000.0),
            (2, "Grid 2", 2000.0),
            (3, "Grid 3", 3000.0),
        ] {
            let mut view = ModelView::new(id(n), name, WorkPlane::default(), 5000.0);
            view.depth = Some([depth, depth]);
            if n == 2 {
                view.grids_visible = false;
                view.hidden_kinds = view
                    .hidden_kinds
                    .hiding(beamcraft_engine::ElementKind::Beam);
            }
            app.views.book.insert(view).unwrap();
        }
        let order = vec![id(1), id(2), id(3)];
        app.browser_action(super::view_panel::BrowserAction::Click(
            id(1),
            true,
            false,
            order.clone(),
        ));
        app.browser_action(super::view_panel::BrowserAction::Click(
            id(2),
            true,
            false,
            order,
        ));
        assert_eq!(app.views.form.id, Some(id(1)));
        app.views.form.folder = "Grids".into();
        app.views.form.depth[0] = "500".into();
        app.views.form.representation = beamcraft_engine::Representation::Simplified;
        app.views.form.hidden = app
            .views
            .form
            .hidden
            .hiding(beamcraft_engine::ElementKind::Plate);
        app.views.use_shown.insert("Grid guides");
        app.submit_view();
        assert!(matches!(&app.views.note, Some(Ok(note)) if note.starts_with("2 views")));
        let view = |app: &App, n| app.views.book.get(&id(n)).unwrap().clone();
        for n in [1, 2] {
            assert_eq!(view(&app, n).folder, "Grids", "view {n}");
            assert!(view(&app, n).grids_visible);
            assert_eq!(
                view(&app, n).representation,
                beamcraft_engine::Representation::Simplified
            );
            assert!(
                !view(&app, n)
                    .hidden_kinds
                    .is_visible(beamcraft_engine::ElementKind::Plate)
            );
        }
        assert!(
            view(&app, 1)
                .hidden_kinds
                .is_visible(beamcraft_engine::ElementKind::Beam)
        );
        assert!(
            !view(&app, 2)
                .hidden_kinds
                .is_visible(beamcraft_engine::ElementKind::Beam)
        );
        // Only the changed value travels: each view keeps its own depth behind the plane and
        // its own name.
        assert_eq!(view(&app, 1).depth, Some([500.0, 1000.0]));
        assert_eq!(view(&app, 2).depth, Some([500.0, 2000.0]));
        assert_eq!(view(&app, 2).name, "Grid 2");
        // An unselected view is untouched.
        assert_eq!(view(&app, 3).folder, "");
        assert_eq!(view(&app, 3).depth, Some([3000.0, 3000.0]));

        // A change one selected view refuses changes none of them.
        app.views.selected = [id(2), id(3)].into_iter().collect();
        app.edit_view(id(2));
        app.views.form.folder = "Bad/".into();
        app.submit_view();
        assert!(matches!(app.views.note, Some(Err(_))));
        assert_eq!(view(&app, 2).folder, "Grids");
        assert_eq!(view(&app, 3).folder, "");
    }

    #[test]
    fn a_visual_style_or_guides_switch_reaches_the_view_and_the_open_form() {
        use beamcraft_engine::RenderMode;
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000001").unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Plan", WorkPlane::default(), 5000.0))
            .unwrap();
        app.activate_view(Some(id));
        app.edit_view(id);
        assert_eq!(app.views.form.id, Some(id));
        assert_eq!(app.views.active_pane().unwrap().mode, RenderMode::Shaded);

        // A switch from the Visual style dropdown or a shortcut lands in the pane, the stored
        // view and the open properties form, so the panel agrees with the viewport and an
        // unrelated Apply keeps the switch (issue 569 item 25).
        app.set_active_mode(RenderMode::Wireframe);
        assert_eq!(app.views.active_pane().unwrap().mode, RenderMode::Wireframe);
        assert_eq!(
            app.views.book.get(&id).unwrap().render_mode,
            RenderMode::Wireframe
        );
        assert_eq!(app.views.form.mode, RenderMode::Wireframe);

        app.set_grids_shown(false);
        assert!(!app.views.active_pane().unwrap().grids);
        assert!(!app.views.book.get(&id).unwrap().grids_visible);
        assert!(!app.views.form.grids);

        // The free 3D pane has no view: its switches stay pane-local and touch no view.
        app.activate_view(None);
        app.set_active_mode(RenderMode::Grey);
        assert_eq!(
            app.views.book.get(&id).unwrap().render_mode,
            RenderMode::Wireframe
        );
    }

    #[test]
    fn a_render_mode_switch_survives_every_reload_and_is_saved() {
        use beamcraft_engine::RenderMode;
        let Some(mut app) = headless() else { return };
        let dir = std::env::temp_dir().join(format!("beamcraft-mode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.source.store = dir.clone();
        deliver(&mut app, refreshed(2));
        app.persist_views();
        let id = app.default_view_id().unwrap();
        app.activate_view(Some(id));

        // Another process changes the same view; the window has switched the mode and written
        // nothing. A new revision reloads the scene: both changes are there.
        let mut theirs = crate::views::load(&dir).unwrap();
        let read = theirs.clone();
        theirs.get_mut(&id).unwrap().favorite = true;
        crate::views::persist(&dir, &theirs, &read).unwrap();
        app.set_active_mode(RenderMode::Transparent);
        for elements in [3, 4] {
            deliver(&mut app, refreshed(elements));
            assert_eq!(app.active_mode(), RenderMode::Transparent);
            let view = app.views.book.get(&id).unwrap();
            assert_eq!(view.render_mode, RenderMode::Transparent);
            assert!(view.favorite);
        }

        // A switch the user makes is written, so the next start opens the same way.
        app.save_display_switch();
        let saved = crate::views::load(&dir).unwrap();
        assert_eq!(saved.get(&id).unwrap().render_mode, RenderMode::Transparent);
        assert!(saved.get(&id).unwrap().favorite);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_status_bar_carries_the_publish_and_cut_outcomes() {
        use super::workbench::Bench;
        let Some(mut app) = headless() else { return };
        // A publish result or refusal stays readable on any bench (issue 569 item 16).
        app.publisher.note = Some(Err("Publication refused, nothing was published: no".into()));
        app.set_bench(Bench::Select);
        assert_eq!(
            app.status_note(),
            Some(Err("Publication refused, nothing was published: no"))
        );
        app.set_bench(Bench::Colour);
        assert!(app.status_note().is_some(), "still shown from any bench");

        // The cut panel's outcome survives the frame that made it (issue 569 item 21).
        app.publisher.note = None;
        app.set_bench(Bench::CutPlane);
        app.cut_note = Some(Err("enter a finite offset".into()));
        assert_eq!(app.status_note(), Some(Err("enter a finite offset")));
        app.cut_note = Some(Ok(
            "Cut applied: 1 user plane(s), work-area box off, 1 effective \
                               half-space(s)."
                .into(),
        ));
        assert!(matches!(app.status_note(), Some(Ok(message)) if message.contains("effective")));
    }

    pub(super) fn select_plate_for_grip_test(app: &mut App, contour: crate::edit::PlateContour) {
        let plate = crate::edit::ElementInfo {
            id: "01990000-0000-7000-8000-000000000001".into(),
            kind: "plate".into(),
            name: "P".into(),
            translation_mm: [0.0; 3],
            contour: Some(contour),
        };
        let details = crate::props::Details {
            fabrication: Vec::new(),
            id: plate.id.clone(),
            kind: plate.kind.clone(),
            revision: crate::props::RevisionStamp {
                revision_id: "r1".into(),
                manifest_digest: "0123456789abcdef".into(),
                sequence: 1,
            },
            name: plate.name.clone(),
            class: 0,
            material: None,
            material_name: None,
            translation_mm: [0.0; 3],
            contour: plate.contour.clone(),
            thickness_mm: Some(20.0),
            thickness_side: None,
            orientation_xyzw: None,
            plate_size_mm: Some([100.0, 100.0]),
            section_mm: None,
            axis_points_mm: None,
            profile: None,
            profile_name: None,
            roll_rad: None,
            section_placement: None,
            level: None,
            levels: Vec::new(),
            shared_definition: None,
            quantities: crate::props::Quantities::default(),
        };
        let id = plate.id.clone();
        app.editor.select(plate);
        app.props.load(&id, Ok(details));
    }

    #[test]
    fn the_contour_grips_stand_down_while_the_selection_reading_is_stale() {
        let Some(mut app) = headless() else { return };
        select_plate_for_grip_test(
            &mut app,
            crate::edit::PlateContour {
                points: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 100.0, 0.0]],
                corners: Vec::new(),
                translation_mm: [0.0; 3],
                orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
        );
        assert!(
            !app.contour_grips_dormant(),
            "a current reading lets the grips show"
        );

        // The head moved under the window (a live refresh): the cached reading lags, so the
        // grips hide until Reload properties re-reads the element (issue 569 item 12).
        app.props.observe_head(Some(crate::props::RevisionStamp {
            revision_id: "r2".into(),
            manifest_digest: "fedcba9876543210".into(),
            sequence: 2,
        }));
        assert!(
            app.contour_grips_dormant(),
            "grips of a moved element would float off the plate"
        );
    }

    #[test]
    fn the_view_tab_offers_a_create_view_dropdown_without_shortcut_captions() {
        use crate::views::Construction;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let mut labels = Vec::new();
        let mut rects = Vec::new();
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        let tab = labels
            .iter()
            .find(|(text, _)| text == "View")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("the View tab was not drawn"));
        labels.clear();
        views_frame(&mut app, &ctx, click(tab), &mut labels, &mut rects);
        assert!(
            !labels.iter().any(|(text, _)| text.contains("Ctrl+P")),
            "a caption still names the shortcut: {labels:?}"
        );
        let button = labels
            .iter()
            .find(|(text, _)| text == "Create view")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("no Create view button: {labels:?}"));

        // The dropdown lists every construction; the popup needs a sizing frame first.
        app.views.form.construction = Construction::CurrentCamera;
        labels.clear();
        views_frame(&mut app, &ctx, click(button), &mut labels, &mut rects);
        let listed = |labels: &[(String, egui::Pos2)]| {
            Construction::ALL
                .iter()
                .all(|(_, label)| labels.iter().any(|(text, _)| text == label))
        };
        for _ in 0..3 {
            if listed(&labels) {
                break;
            }
            labels.clear();
            views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        }
        assert!(
            listed(&labels),
            "the constructions were not listed: {labels:?}"
        );
        let plan = labels
            .iter()
            .find(|(text, _)| text == "Plan (XY plane)")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("no Plan item: {labels:?}"));
        views_frame(&mut app, &ctx, click(plan), &mut labels, &mut rects);
        assert_eq!(app.views.form.construction, Construction::PlanXy);
        assert_eq!(
            app.bench,
            super::workbench::Bench::View,
            "choosing a construction opens the form in the panel"
        );
        assert_eq!(app.views.subject, crate::views::Subject::NewView);
    }

    /// Hands `app` a finished click lookup, as the pick worker would.
    fn answer_select(app: &mut App, result: Result<Option<crate::command::Selected>, ToolError>) {
        let (tx, rx) = std::sync::mpsc::channel();
        app.begin_select(rx);
        tx.send(result).unwrap();
        app.poll_select();
    }

    /// A lookup that hit a part whose details could not be read.
    fn a_part() -> Result<Option<crate::command::Selected>, ToolError> {
        Ok(Some(crate::command::Selected {
            id: "x".into(),
            info: Err(ToolError::local("NOT_FOUND", "no details")),
            details: Err(ToolError::local("NOT_FOUND", "no details")),
        }))
    }

    #[test]
    fn an_empty_click_shows_the_view_properties_in_the_panel() {
        use super::workbench::Bench;
        use crate::views::Subject;
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let default = app.default_view_id().expect("a model has a default view");
        // The default view is a view like the others: its properties show in the panel.
        answer_select(&mut app, Ok(None));
        assert_eq!(app.bench, Bench::View);
        assert_eq!(app.views.subject, Subject::SavedView(default));
        assert_eq!(app.views.form.name, "3D View");
        assert!(app.views.form.default);

        // A saved view: its properties, and an unsaved edit survives another empty click.
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000001").unwrap();
        let plan = ModelView::new(id, "Plan", WorkPlane::default(), 5000.0);
        app.views.book.insert(plan).unwrap();
        app.activate_view(Some(id));
        answer_select(&mut app, Ok(None));
        assert_eq!(app.views.subject, Subject::SavedView(id));
        app.views.form.span = "1234".into();
        answer_select(&mut app, Ok(None));
        assert_eq!(app.views.form.span, "1234");

        // A part picked shows its own properties, from any view's panel.
        answer_select(&mut app, a_part());
        assert_eq!(app.bench, Bench::Select);
        app.activate_view(None);
        assert_eq!(app.views.active(), Some(default));
        answer_select(&mut app, Ok(None));
        assert_eq!(app.views.subject, Subject::SavedView(default));
        answer_select(&mut app, a_part());
        assert_eq!(app.bench, Bench::Select);

        // A new view's form stays through a miss.
        app.begin_view(crate::views::Construction::PlanXy);
        answer_select(&mut app, Ok(None));
        assert_eq!(app.views.subject, Subject::NewView);
        assert_eq!(app.bench, Bench::View);

        // Leaving the bench resets the subject; Esc closes the panel.
        app.set_bench(Bench::Select);
        assert_eq!(app.views.subject, Subject::FreeView(None));
        app.show_view_properties();
        assert_eq!(app.bench, Bench::View);
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        app_frame(&mut app, &ctx, escape());
        assert_eq!(app.bench, Bench::Select);
    }

    #[test]
    fn the_project_browser_lists_tabs_folders_and_views_without_a_model_views_group() {
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let mut root = ModelView::new(
            Uuid7::parse("019a7bf0-0000-7000-8000-000000000011").unwrap(),
            "Elevation A",
            WorkPlane::default(),
            5000.0,
        );
        root.favorite = true;
        let mut planned = ModelView::new(
            Uuid7::parse("019a7bf0-0000-7000-8000-000000000012").unwrap(),
            "Level 1",
            WorkPlane::default(),
            5000.0,
        );
        "Plans".clone_into(&mut planned.folder);
        planned.temporary = true;
        app.views.book.create_folder("Plans").unwrap();
        app.views.book.insert(root).unwrap();
        app.views.book.insert(planned).unwrap();
        let labels = app_frame(&mut app, &ctx, vec![]);
        let shown: Vec<&str> = labels.iter().map(|(t, _)| t.as_str()).collect();
        for expected in ["3D View", "Plans", "Elevation A", "Level 1"] {
            assert!(shown.contains(&expected), "{expected} is listed: {shown:?}");
        }
        for gone in [
            "Model views",
            "Project browser",
            "Model information",
            "Search views and sheets",
            "3D view",
        ] {
            assert!(!shown.contains(&gone), "{gone} is gone");
        }
        // A folder made inside another is listed under it by its own name.
        app.views
            .book
            .create_folder(&crate::views::new_folder_path("Plans", "Level 2"))
            .unwrap();
        let labels = app_frame(&mut app, &ctx, vec![]);
        let shown: Vec<&str> = labels.iter().map(|(t, _)| t.as_str()).collect();
        assert!(shown.contains(&"Level 2"), "{shown:?}");
        assert!(!shown.contains(&"Plans/Level 2"), "{shown:?}");
        // A click on a view shows its properties without opening it; a double click opens it.
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000011").unwrap();
        let open = app.views.panes.len();
        app.browser_action(super::view_panel::BrowserAction::Click(
            id,
            false,
            false,
            vec![id],
        ));
        assert_eq!(app.views.subject, crate::views::Subject::SavedView(id));
        assert_eq!(app.views.panes.len(), open);
        app.browser_action(super::view_panel::BrowserAction::Activate(id));
        assert_eq!(app.views.active(), Some(id));
        // A view dropped on a folder moves into it.
        app.browser_action(super::view_panel::BrowserAction::Move(
            id,
            "Plans/Level 2".into(),
        ));
        assert_eq!(app.views.book.get(&id).unwrap().folder, "Plans/Level 2");
    }

    #[test]
    fn a_browser_folder_renames_in_place_and_deletes_keeping_its_views() {
        use super::view_panel::BrowserAction;
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let mut plan = ModelView::new(
            Uuid7::parse("019a7bf0-0000-7000-8000-000000000031").unwrap(),
            "Plan",
            WorkPlane::default(),
            5000.0,
        );
        plan.folder = "Levlels".into();
        app.views.book.insert(plan).unwrap();
        // A wrong name is fixed in place.
        app.browser_action(BrowserAction::StartRename("Levlels".into()));
        assert_eq!(
            app.views.folder_rename,
            Some(("Levlels".to_owned(), "Levlels".to_owned()))
        );
        app.browser_action(BrowserAction::RenameFolder(
            "Levlels".into(),
            "Levels".into(),
        ));
        assert!(app.views.folder_rename.is_none());
        let folder_of = |app: &super::App| app.views.book.find("Plan").unwrap().folder.clone();
        assert_eq!(folder_of(&app), "Levels");
        // Deleting the folder keeps the view, one level up.
        app.browser_action(BrowserAction::DeleteFolder("Levels".into()));
        assert!(app.views.book.find("Plan").is_some(), "the view stays");
        assert_eq!(folder_of(&app), "");
        assert!(!app.views.book.folders().any(|f| f == "Levels"));
    }

    #[test]
    fn the_view_panel_keeps_its_width_from_frame_to_frame() {
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        app.show_view_properties();
        let at = |labels: &[(String, egui::Pos2)]| {
            labels
                .iter()
                .find(|(t, _)| t == "Projection")
                .map(|(_, p)| *p)
                .unwrap_or_else(|| panic!("no Projection row: {labels:?}"))
        };
        let first = at(&app_frame(&mut app, &ctx, vec![]));
        let mut last = first;
        for _ in 0..12 {
            last = at(&app_frame(&mut app, &ctx, vec![]));
        }
        assert_eq!(first, last, "the panel grew or shrank while idle");
    }

    #[test]
    fn the_default_view_is_a_view_like_the_others_that_stays_and_can_move() {
        use super::view_panel::BrowserAction;
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let default = app.default_view_id().expect("a model has a default view");
        assert_eq!(app.views.book.get(&default).unwrap().name, "3D View");
        let pane = app.views.active_pane().unwrap();
        assert_eq!(pane.view, Some(default));
        assert_eq!(pane.title, "3D View");

        // It cannot be deleted while it is the default.
        app.browser_action(BrowserAction::Delete(default));
        assert_eq!(app.views.confirm_delete, None);
        assert!(matches!(app.views.note, Some(Err(_))));
        app.browser_action(BrowserAction::ConfirmDelete(default));
        assert!(app.views.book.get(&default).is_some());

        // Another view takes the mark; then the old one is an ordinary view.
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000021").unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Plan", WorkPlane::default(), 5000.0))
            .unwrap();
        app.activate_view(Some(id));
        app.browser_action(BrowserAction::SetDefault(id));
        assert_eq!(app.default_view_id(), Some(id));
        assert!(!app.views.book.get(&default).unwrap().is_default);
        // "No particular view" now means the new default.
        app.browser_action(BrowserAction::Close(id));
        app.activate_view(None);
        assert_eq!(app.views.active(), Some(id));
        app.browser_action(BrowserAction::ConfirmDelete(default));
        assert!(app.views.book.get(&default).is_none());
    }

    #[test]
    fn a_model_without_a_default_view_gets_one() {
        let Some(mut app) = headless() else { return };
        let default = app.default_view_id().unwrap();
        // A book from a file written before the default view existed has none.
        let mut view = app.views.book.get(&default).unwrap().clone();
        view.is_default = false;
        app.views.book =
            beamcraft_engine::views::ViewBook::from_parts(vec![view], Vec::new()).unwrap();
        assert!(app.default_view_id().is_none());
        app.ensure_default_view();
        let made = app.views.book.default_view().unwrap();
        assert_eq!(made.name, "3D View (2)");
        assert_eq!(app.views.book.len(), 2);
        // A second call changes nothing.
        app.ensure_default_view();
        assert_eq!(app.views.book.len(), 2);
    }

    #[test]
    fn a_tool_prompts_in_the_status_bar_and_not_in_the_properties() {
        use super::workbench::Bench;
        use crate::views::Construction;
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let shown = |app: &mut App| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| app.inspector(ui),
            );
            let texts: Vec<String> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            texts
        };
        let check = |app: &mut App, what: &str| {
            shown(app);
            let texts = shown(app);
            assert!(!texts.is_empty(), "{what}: the panel is drawn");
            for text in &texts {
                assert!(
                    !text.contains("Click ")
                        && !text.contains("picked")
                        && !text.contains("picking")
                        && (!text.starts_with("Pick ") || text == "Pick two points in view"),
                    "{what}: {text}"
                );
            }
            let prompt = app.status_note().expect(what).expect(what).to_owned();
            assert!(
                prompt.starts_with("Click ") || prompt.starts_with("Pick "),
                "{what}: {prompt}"
            );
        };
        for construction in [
            Construction::TwoPoints,
            Construction::ThreePoints,
            Construction::Surface,
            Construction::SurfaceEdge,
        ] {
            app.begin_view(construction);
            check(&mut app, construction.label());
        }
        for (bench, name) in [
            (Bench::Weld, "weld"),
            (Bench::Bolt, "bolt"),
            (Bench::Pass, "pass"),
            (Bench::Assembly, "assembly"),
            (Bench::Array, "array"),
            (Bench::Move, "move"),
            (Bench::Copy, "copy"),
            (Bench::Delete, "delete"),
        ] {
            app.set_bench(bench);
            app.edit_note = None;
            check(&mut app, name);
        }
    }

    #[test]
    fn a_view_by_three_picked_points_and_windows_capped_at_eight() {
        use crate::views::Construction;
        let Some(mut app) = headless() else { return };
        let dir = std::env::temp_dir().join(format!("beamcraft-v12-picks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.source.store = dir.clone();
        deliver(&mut app, refreshed(2));
        // Picks land on a work plane far from the model, so no snap takes them.
        let input = beamcraft_engine::work_plane::WorkPlane::parallel("xy", -50_000.0).unwrap();
        app.install_plane(Some(input));
        let down = |x: f64, y: f64| crate::edit::Ray {
            origin: [x, y, 0.0],
            direction: [0.0, 0.0, -1.0],
        };
        app.begin_view(Construction::ThreePoints);
        app.views.form.name = "Inclined".into();
        app.view_click(down(500_000.0, 500_000.0));
        app.view_click(down(501_000.0, 500_000.0));
        // A third point on the line through the first two makes no plane: it is dropped and the
        // two earlier points stay for another try.
        app.view_click(down(502_000.0, 500_000.0));
        assert_eq!(app.views.picking.as_ref().map(|p| p.points.len()), Some(2));
        assert!(matches!(app.views.note, Some(Err(_))));
        app.view_click(down(500_000.0, 501_000.0));
        // The last pick fills the plane and waits for Apply.
        assert!(app.views.picking.is_none());
        assert!(app.views.form.picked);
        assert!(
            app.views.book.find("Inclined").is_none(),
            "nothing is created yet"
        );
        assert!(
            matches!(app.views.note, Some(Ok(_))),
            "{:?}",
            app.views.note
        );
        app.submit_view();
        let view = app.views.book.find("Inclined").unwrap().clone();
        assert!((view.plane.normal()[2] - 1.0).abs() < 1e-9);
        assert_eq!(view.plane.origin(), [500_000.0, 500_000.0, -50_000.0]);

        // Esc mid-pick cancels it; Apply then refuses instead of using a default plane.
        let before = app.views.book.len();
        app.begin_view(Construction::ThreePoints);
        app.view_click(down(600_000.0, 600_000.0));
        app.view_click(down(601_000.0, 600_000.0));
        app.views.picking = None;
        app.submit_view();
        assert_eq!(
            app.views.note,
            Some(Err("Pick the points in the model first.".into()))
        );
        assert_eq!(app.views.book.len(), before);

        // Panes are display-only and bounded; before any work-area frame none is placed.
        for _ in 0..(crate::views::MAX_WINDOWS + 2) {
            app.open_pane(None);
        }
        assert_eq!(app.views.panes.len(), crate::views::MAX_WINDOWS);
        assert!(app.views.panes.iter().all(|p| !p.placed));
        assert!(
            matches!(app.views.note, Some(Err(_))),
            "the cap is reported"
        );
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        let mut labels = Vec::new();
        let mut rects = Vec::new();
        // The first work-area frame opens every pane as a tab of one group over the whole area,
        // the active one shown.
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        let area = app.views.area.unwrap();
        assert!(app.views.panes.iter().all(|p| p.placed && p.rect == area));
        assert_eq!(app.views.panes.iter().filter(|p| p.shown).count(), 1);
        assert!(app.views.active_pane().unwrap().shown);
        // Tiled, the panes get groups of their own inside the area.
        app.arrange(super::work_area::Arrange::TileVertical);
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        assert_eq!(app.views.dock.groups().len(), crate::dock::MAX_GROUPS);
        assert!(app.views.panes.iter().all(|p| !p.maximized));
        assert!(app.views.panes.iter().all(|p| area.contains_rect(p.rect)));
        // The active tab's close glyph closes it.
        let active = app.views.active_pane().unwrap().key;
        let close = app
            .views
            .tabs_drawn
            .iter()
            .find(|(k, _, _)| *k == active)
            .unwrap()
            .2
            .center();
        views_frame(&mut app, &ctx, click(close), &mut labels, &mut rects);
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        assert_eq!(
            app.views.panes.len(),
            crate::views::MAX_WINDOWS - 1,
            "the close button did not close the pane"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_section_by_two_picked_points_looks_across_the_line_and_restores() {
        use crate::views::Construction;
        let Some(mut app) = headless() else { return };
        let dir = std::env::temp_dir().join(format!("beamcraft-v09-picks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.source.store = dir.clone();
        deliver(&mut app, refreshed(2));
        let token = app.loaded.as_ref().unwrap().snapshot.token().clone();
        let spatial = app
            .views
            .active_pane()
            .unwrap()
            .camera
            .frame(app.view_origin())
            .unwrap();
        // The section line lies on the XY work plane 50 m below the model, so the picks land
        // on that plane and no snap takes them.
        let input = beamcraft_engine::work_plane::WorkPlane::parallel("xy", -50_000.0).unwrap();
        app.install_plane(Some(input));
        let down = |x: f64, y: f64| crate::edit::Ray {
            origin: [x, y, 0.0],
            direction: [0.0, 0.0, -1.0],
        };
        app.begin_view(Construction::TwoPoints);
        app.views.form.name = "Section A-B".into();
        app.view_click(down(500_000.0, 500_000.0));
        app.view_click(down(501_000.0, 500_500.0));
        // Two picks fill the plane; nothing is created before Apply.
        assert!(app.views.picking.is_none());
        assert!(app.views.form.picked);
        assert!(app.views.book.find("Section A-B").is_none());
        app.submit_view();
        assert!(
            matches!(app.views.note, Some(Ok(_))),
            "{:?}",
            app.views.note
        );
        let view = app.views.book.find("Section A-B").unwrap().clone();
        let ab = [1000.0, 500.0, 0.0];
        assert_eq!(view.plane.origin(), [500_000.0, 500_000.0, -50_000.0]);
        let n = view.plane.normal();
        assert!(n[2].abs() < 1e-9, "the section stands vertically: {n:?}");
        assert!(
            (n[0] * ab[0] + n[1] * ab[1]).abs() < 1e-9,
            "the view looks across the line, not along it: {n:?}"
        );
        assert_eq!(
            crate::views::view_kind(&view),
            crate::views::ViewKind::Vertical
        );
        let camera = app.views.active_pane().unwrap().camera;
        assert!(camera.is_aligned() && camera.is_orthographic());
        let (frame, _) = camera.frame(app.view_origin()).unwrap();
        let looked = frame.normal();
        assert!(
            looked.iter().zip(n).all(|(a, b)| (a - b).abs() < 1e-6),
            "the camera looks along the section plane's normal: {looked:?} vs {n:?}"
        );
        assert_eq!(
            app.tools.plane,
            Some(view.plane),
            "the view plane is the input frame"
        );
        let first = app.views.active_pane().unwrap().camera;

        // Leaving for the free view and coming back restores the camera as the user left it,
        // not the view's own construction.
        let mut wandered = app.views.active_pane().unwrap().camera;
        wandered
            .navigate([0.5, 0.3], [800.0, -300.0], -1.0)
            .unwrap();
        app.views.active_pane_mut().unwrap().camera = wandered;
        let left = wandered.frame(app.view_origin()).unwrap();
        app.activate_view(None);
        assert_eq!(
            app.views
                .active_pane()
                .unwrap()
                .camera
                .frame(app.view_origin())
                .unwrap(),
            spatial
        );
        // The free view comes back with the work plane it had, not the section's.
        assert_eq!(app.tools.plane, Some(input));
        app.activate_view(Some(view.id));
        assert_eq!(
            app.views
                .active_pane()
                .unwrap()
                .camera
                .frame(app.view_origin())
                .unwrap(),
            left
        );
        assert_eq!(app.tools.plane, Some(view.plane));

        // A depth slab clips the display and never the model.
        app.edit_view(view.id);
        app.views.form.depth_on = true;
        app.views.form.depth = ["1200".into(), "800".into()];
        app.submit_view();
        assert!(
            matches!(app.views.note, Some(Ok(_))),
            "{:?}",
            app.views.note
        );
        let stored = app.views.book.get(&view.id).unwrap().clone();
        assert_eq!(stored.depth, Some([1200.0, 800.0]));
        assert_eq!(
            crate::views::display_clip(None, Some(&stored))
                .unwrap()
                .planes
                .len(),
            2
        );
        let towards = [
            stored.plane.origin()[0] + n[0] * 1000.0,
            stored.plane.origin()[1] + n[1] * 1000.0,
            stored.plane.origin()[2],
        ];
        let beyond = [
            stored.plane.origin()[0] + n[0] * 2000.0,
            stored.plane.origin()[1] + n[1] * 2000.0,
            stored.plane.origin()[2],
        ];
        assert!(stored.contains(towards));
        assert!(!stored.contains(beyond));

        // A restart reads the sidecar and rebuilds the same camera deterministically: the
        // wander is forgotten and the view looks across its line again. The pane leaves the
        // view first, so the activation below really rebuilds the camera instead of
        // returning early on a pane that already shows it.
        app.activate_view(None);
        app.views.cameras.clear();
        app.views.book = crate::views::load(&dir).unwrap();
        app.activate_view(Some(view.id));
        let restarted = app.views.active_pane().unwrap().camera;
        // The sidecar is a float document: the round trip may bend the basis by ~1e-16, so
        // the rebuilt frame is compared to the first one with that slack, componentwise.
        let (rebuilt, rebuilt_span) = restarted.frame(app.view_origin()).unwrap();
        let (held, held_span) = first.frame(app.view_origin()).unwrap();
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(p, q)| (p - q).abs() < 1e-9);
        assert!(
            near(rebuilt.origin(), held.origin())
                && near(rebuilt.x(), held.x())
                && near(rebuilt.y(), held.y())
                && near(rebuilt.normal(), held.normal())
                && (rebuilt_span - held_span).abs() < 1e-6,
            "the restored camera is the view's own construction: {rebuilt:?} vs {held:?}"
        );
        assert_ne!(
            restarted.frame(app.view_origin()).unwrap(),
            left,
            "the session wander does not survive a restart"
        );
        assert_eq!(
            crate::views::load(&dir).unwrap().len(),
            2,
            "the sidecar keeps the default view and the section"
        );
        assert_eq!(app.loaded.as_ref().unwrap().snapshot.token(), &token);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A press and, in a later frame, the release of the primary button at `pos`.
    fn press(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    /// The release of the primary button at `pos`.
    fn release(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    /// A context with the window's fonts and theme.
    fn views_context() -> egui::Context {
        let ctx = egui::Context::default();
        super::inter(&ctx);
        crate::theme::install(&ctx);
        ctx
    }

    #[test]
    fn a_click_activates_the_topmost_pane_under_the_pointer() {
        let Some(mut app) = headless() else { return };
        app.open_pane(None);
        app.open_pane(None);
        assert_eq!(app.views.panes.len(), 3);
        let ctx = views_context();
        let (mut labels, mut rects) = (Vec::new(), Vec::new());
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        app.arrange(super::work_area::Arrange::TileVertical);
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        // A click in the bottom pane's body raises it.
        let first = app.views.panes[0].key;
        let rect = app.views.panes[0].rect;
        let inside = crate::panes::chrome(rect).body.center();
        views_frame(&mut app, &ctx, click(inside), &mut labels, &mut rects);
        assert_eq!(app.views.active_pane().unwrap().key, first);
        // The focus is applied after the drawing: the next frame strokes its frame as active.
        // The frame runs round the view's image, under the tab strip.
        rects.clear();
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        let link = crate::theme::Palette::of(ctx.theme()).link;
        let body = crate::panes::chrome(rect).body;
        assert!(
            rects.iter().any(|(r, c)| *r == body && *c == link),
            "no active frame around {rect:?}: {rects:?}"
        );
        // As tabs of one group only the shown tab takes a click in the body; a click on another
        // tab shows it and makes it active.
        app.arrange(super::work_area::Arrange::Tabs);
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        let shown = app.views.active_pane().unwrap().key;
        let body = crate::panes::chrome(app.views.area.unwrap()).body.center();
        views_frame(&mut app, &ctx, click(body), &mut labels, &mut rects);
        assert_eq!(app.views.active_pane().unwrap().key, shown);
        let (other, tab, _) = *app
            .views
            .tabs_drawn
            .iter()
            .find(|(k, _, _)| *k != shown)
            .unwrap();
        views_frame(
            &mut app,
            &ctx,
            // Away from the close glyph, which macOS puts on the tab's left.
            click(if crate::theme::TAB_CLOSE_LEADING {
                tab.right_center() - egui::vec2(10.0, 0.0)
            } else {
                tab.left_center() + egui::vec2(10.0, 0.0)
            }),
            &mut labels,
            &mut rects,
        );
        assert_eq!(app.views.active_pane().unwrap().key, other);
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        assert!(app.views.dock.is_shown(other) && !app.views.dock.is_shown(shown));
    }

    #[test]
    fn the_focusing_click_is_swallowed_until_its_release() {
        let Some(mut app) = headless() else { return };
        app.open_pane(None);
        let ctx = views_context();
        let (mut labels, mut rects) = (Vec::new(), Vec::new());
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        app.arrange(super::work_area::Arrange::TileVertical);
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        app.set_bench(super::workbench::Bench::Beam);
        let lower = app.views.panes[0].key;
        let at = crate::panes::chrome(app.views.panes[0].rect).body.center();
        // The press focuses the lower pane and is remembered.
        views_frame(&mut app, &ctx, press(at), &mut labels, &mut rects);
        assert_eq!(app.views.active_pane().unwrap().key, lower);
        assert_eq!(app.views.focus_press, Some(lower));
        // Its release places no point.
        views_frame(&mut app, &ctx, release(at), &mut labels, &mut rects);
        assert!(app.beam.start().is_none(), "{:?}", app.tool_note);
        assert_eq!(app.views.focus_press, None);
        // The next click in the active pane places one.
        views_frame(&mut app, &ctx, click(at), &mut labels, &mut rects);
        assert!(app.beam.start().is_some(), "{:?}", app.tool_note);

        // With the Select tool the focusing click also selects.
        app.set_bench(super::workbench::Bench::Select);
        deliver(&mut app, refreshed(2));
        let other = app.views.panes[0].key;
        let at = crate::panes::chrome(app.views.panes[0].rect).body.center();
        views_frame(&mut app, &ctx, press(at), &mut labels, &mut rects);
        assert_eq!(app.views.active_pane().unwrap().key, other);
        assert!(app.select_job.is_none());
        views_frame(&mut app, &ctx, release(at), &mut labels, &mut rects);
        assert!(app.select_job.is_some(), "the focusing click selects");
    }

    #[test]
    fn a_press_on_a_popup_over_the_work_area_does_not_focus_a_pane() {
        let Some(mut app) = headless() else { return };
        app.open_pane(None);
        let ctx = views_context();
        let (mut labels, mut rects) = (Vec::new(), Vec::new());
        // Without the project browser the work area reaches the left edge, under the ribbon.
        let mut frame = |app: &mut App,
                         events: Vec<egui::Event>,
                         labels: &mut Vec<(String, egui::Pos2)>,
                         over: &dyn Fn(&egui::Context)| {
            views_frame_with(app, &ctx, events, labels, &mut rects, false, over);
        };
        let none = |_: &egui::Context| {};
        frame(&mut app, vec![], &mut labels, &none);
        // Side by side; the tiles start with the active pane on the left, so the right one is
        // focused to leave the lower pane on the left, under the ribbon's popups.
        app.arrange(super::work_area::Arrange::TileVertical);
        let right = app.views.panes[0].key;
        app.focus_pane(right);
        frame(&mut app, vec![], &mut labels, &none);
        let active = app.views.active_pane().unwrap().key;
        assert_eq!(active, right);
        let at = crate::panes::chrome(app.views.panes[0].rect).body.center();
        // An area lying over the lower pane: `layer_id_at` reads last frame's layer rects.
        let over = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("over"))
                .order(egui::Order::Foreground)
                .fixed_pos(at - egui::vec2(40.0, 12.0))
                .show(ctx, |ui| {
                    let _ = ui.button("Over the pane");
                });
        };
        for _ in 0..2 {
            frame(&mut app, vec![], &mut labels, &over);
        }
        frame(&mut app, click(at), &mut labels, &over);
        assert_eq!(app.views.active_pane().unwrap().key, active);

        // The same with the ribbon's Create view popup: choosing an entry over a pane focuses
        // nothing.
        labels.clear();
        frame(&mut app, vec![], &mut labels, &none);
        let tab = labels.iter().find(|(t, _)| t == "View").unwrap().1;
        frame(&mut app, click(tab), &mut labels, &none);
        labels.clear();
        frame(&mut app, vec![], &mut labels, &none);
        let button = labels.iter().find(|(t, _)| t == "Create view").unwrap().1;
        frame(&mut app, click(button), &mut labels, &none);
        let entry = "From the current camera";
        let mut at = None;
        for _ in 0..3 {
            labels.clear();
            frame(&mut app, vec![], &mut labels, &none);
            at = labels.iter().find(|(t, _)| t == entry).map(|(_, p)| *p);
            if at.is_some() {
                break;
            }
        }
        let at = at.unwrap_or_else(|| panic!("the popup did not open: {labels:?}"));
        let area = app.views.area.unwrap();
        assert!(area.contains(at), "the entry lies over the work area");
        let under = crate::panes::topmost_at(&app.views.panes, at);
        assert!(under.is_some() && under != Some(active), "{under:?}");
        frame(&mut app, click(at), &mut labels, &none);
        assert_eq!(app.views.active_pane().unwrap().key, active);
        assert_eq!(
            app.views.form.construction,
            crate::views::Construction::CurrentCamera
        );
    }

    #[test]
    fn arranging_four_windows_tiles_a_two_by_two_grid() {
        use super::work_area::Arrange;
        let Some(mut app) = headless() else { return };
        for _ in 0..3 {
            app.open_pane(None);
        }
        let ctx = views_context();
        let (mut labels, mut rects) = (Vec::new(), Vec::new());
        views_frame_with(
            &mut app,
            &ctx,
            vec![],
            &mut labels,
            &mut rects,
            false,
            |_| {},
        );
        app.arrange(Arrange::Tile);
        let columns: std::collections::BTreeSet<u32> = app
            .views
            .panes
            .iter()
            .map(|p| p.rect.min.x.to_bits())
            .collect();
        let rows: std::collections::BTreeSet<u32> = app
            .views
            .panes
            .iter()
            .map(|p| p.rect.min.y.to_bits())
            .collect();
        assert_eq!((columns.len(), rows.len()), (2, 2));
        assert!(app.views.panes.iter().all(|p| !p.maximized));
    }

    #[test]
    fn arrange_lays_the_panes_out_inside_the_work_area() {
        use super::work_area::Arrange;
        let Some(mut app) = headless() else { return };
        for _ in 0..3 {
            app.open_pane(None);
        }
        assert_eq!(app.views.panes.len(), 4);
        let ctx = views_context();
        let (mut labels, mut rects) = (Vec::new(), Vec::new());
        // Without the project browser the work area is wide enough for four columns of at
        // least the minimum width.
        let mut frame = |app: &mut App, events: Vec<egui::Event>, labels: &mut Vec<_>| {
            views_frame_with(app, &ctx, events, labels, &mut rects, false, |_| {});
        };
        frame(&mut app, vec![], &mut labels);
        let find = |labels: &[(String, egui::Pos2)], text: &str| {
            labels.iter().find(|(t, _)| t == text).map(|(_, p)| *p)
        };
        let tab = find(&labels, "View").unwrap();
        labels.clear();
        frame(&mut app, click(tab), &mut labels);
        let button = find(&labels, "Arrange").unwrap_or_else(|| panic!("no Arrange: {labels:?}"));
        labels.clear();
        frame(&mut app, click(button), &mut labels);
        let mut entry = find(&labels, "Tile vertical");
        for _ in 0..3 {
            if entry.is_some() {
                break;
            }
            labels.clear();
            frame(&mut app, vec![], &mut labels);
            entry = find(&labels, "Tile vertical");
        }
        let entry = entry.unwrap_or_else(|| panic!("the Arrange popup did not open: {labels:?}"));
        for item in ["Tabs", "Tile horizontal", "Maximize / restore"] {
            assert!(find(&labels, item).is_some(), "no {item}: {labels:?}");
        }
        let active = app.views.active_pane().unwrap().key;
        frame(&mut app, click(entry), &mut labels);
        // Four columns side by side, the active pane leftmost; the z-order is unchanged.
        let area = app.views.area.unwrap();
        assert_eq!(app.views.active_pane().unwrap().key, active);
        let mut columns: Vec<egui::Rect> = app.views.panes.iter().map(|p| p.rect).collect();
        assert!(app.views.panes.iter().all(|p| !p.maximized));
        assert!(
            columns.iter().all(|r| area.contains_rect(*r)),
            "{columns:?}"
        );
        assert!(
            columns
                .iter()
                .all(|r| (r.min.y, r.max.y) == (area.min.y, area.max.y)),
            "not full height in {area:?}: {columns:?}"
        );
        assert_eq!(app.views.active_pane().unwrap().rect.min.x, area.min.x);
        columns.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
        for (r, next) in columns.iter().zip(columns.iter().skip(1)) {
            assert_eq!(r.max.x, next.min.x, "{columns:?}");
        }
        // Maximize the active column, then restore.
        let before = app.views.active_pane().unwrap().rect;
        app.arrange(Arrange::ToggleMaximize);
        let pane = app.views.active_pane().unwrap();
        assert!(pane.maximized);
        assert_eq!(pane.rect, area);
        app.arrange(Arrange::ToggleMaximize);
        let pane = app.views.active_pane().unwrap();
        assert!(!pane.maximized);
        assert_eq!(pane.rect, before);
        // Tabs put every view in one group over the whole area, the active one shown.
        app.arrange(Arrange::Tabs);
        assert_eq!(app.views.active_pane().unwrap().key, active);
        assert!(
            app.views
                .panes
                .iter()
                .all(|p| p.rect == area && !p.maximized)
        );
        assert_eq!(app.views.panes.iter().filter(|p| p.shown).count(), 1);
        // Before any work-area frame there is nothing to lay out over.
        app.views.area = None;
        app.arrange(Arrange::TileHorizontal);
        assert_eq!(app.views.active_pane().unwrap().rect, area);
    }

    #[test]
    fn a_double_click_in_the_browser_opens_the_view_as_a_tab() {
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let ctx = views_context();
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000031").unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Plan A", WorkPlane::default(), 5000.0))
            .unwrap();
        let labels = app_frame(&mut app, &ctx, vec![]);
        let at = labels.iter().find(|(t, _)| t == "Plan A").unwrap().1;
        let tabs = app.views.panes.len();
        app_frame(&mut app, &ctx, click(at));
        assert_eq!(app.views.panes.len(), tabs, "a single click only selects");
        assert_eq!(app.views.subject, crate::views::Subject::SavedView(id));
        let mut both = click(at);
        both.extend(click(at));
        app_frame(&mut app, &ctx, both);
        app_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.views.active(), Some(id), "the double click opens it");
        assert_eq!(app.views.panes.len(), tabs + 1);
    }

    #[test]
    fn a_view_takes_environment_filters_presets_and_new_filters() {
        use beamcraft_engine::filter::Operator;
        use beamcraft_engine::views::{
            FilterCondition, FilterField, FilterOverride, ModelView, ViewFilter,
        };
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let dir = std::env::temp_dir().join(format!("beamcraft-vf-ui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.source.store = dir.join("store");
        app.source.config_dir = Some(dir.join("config"));
        // The environment offers a filter and a preset that uses it.
        let columns = ViewFilter::new(
            "Columns",
            vec![FilterCondition::new(
                FilterField::Type,
                Operator::Eq,
                "column",
            )],
        );
        let mut faded = ModelView::new(
            Uuid7::parse("019a7bf0-0000-7000-8000-000000000099").unwrap(),
            "x",
            WorkPlane::default(),
            8000.0,
        );
        faded.overrides = vec![FilterOverride::parse_spec("Columns|show|0.5,0.5,0.5|0.7").unwrap()];
        app.tools.definitions.view_filters = vec![columns];
        app.tools.definitions.view_presets =
            vec![beamcraft_engine::presets::ViewPreset::from_view(
                "Columns faded",
                &faded,
            )];
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000021").unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Plan 1", WorkPlane::default(), 5000.0))
            .unwrap();
        assert_eq!(app.filter_choices().len(), 1);
        assert_eq!(app.preset_choices().len(), 1);
        // Filling the form from the preset and applying brings the filter into the model.
        app.edit_view(id);
        let preset = app.preset_choices().remove(0);
        app.views.form.copy_preset(&preset);
        assert_eq!(app.views.form.overrides.len(), 1);
        app.submit_view();
        assert!(
            app.views.book.filter("Columns").is_some(),
            "{:?}",
            app.views.note
        );
        let view = app.views.book.get(&id).unwrap();
        assert_eq!(view.overrides[0].transparency, 0.7);
        // A discipline preset carries no camera: the view keeps its own visible height.
        assert_eq!(view.span_mm, 5000.0);
        // A new filter from the editor joins the view's form; Apply keeps it.
        app.open_filter_editor(None);
        let (mut filter, previous) = app.views.filter_edit.clone().unwrap();
        assert!(previous.is_none());
        filter.name = "Main beams".into();
        app.views.filter_edit = Some((filter.clone(), None));
        app.views.book.save_filter(filter.clone(), None).unwrap();
        app.views.filter_edit = None;
        app.views
            .form
            .overrides
            .push(FilterOverride::parse_spec("Main beams|hide").unwrap());
        app.submit_view();
        assert_eq!(app.views.book.get(&id).unwrap().overrides.len(), 2);
        // The overlay waits for the matches, then hides and colours by the first override.
        app.save_preset_from_form("Two filters");
        assert!(app.views.presets.find("Two filters").is_some());
        // The user's presets are personal configuration: they come back on the next open.
        let (again, note) = crate::views::load_presets(app.source.config_dir.as_deref());
        assert!(note.is_none() && again.find("two filters").is_some());
        // A view preset applied from the browser fills the view at once.
        app.browser_action(super::view_panel::BrowserAction::ApplyPreset(
            id,
            "Columns faded".into(),
        ));
        assert_eq!(app.views.book.get(&id).unwrap().overrides.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dragged_tab_splits_the_group_it_is_dropped_on() {
        let Some(mut app) = headless() else { return };
        app.open_pane(None);
        let ctx = views_context();
        let (mut labels, mut rects) = (Vec::new(), Vec::new());
        views_frame_with(
            &mut app,
            &ctx,
            vec![],
            &mut labels,
            &mut rects,
            false,
            |_| {},
        );
        assert_eq!(app.views.dock.groups().len(), 1);
        let area = app.views.area.unwrap();
        let (key, tab, _) = app.views.tabs_drawn[0];
        let from = tab.center() - egui::vec2(10.0, 0.0);
        let to = egui::pos2(area.max.x - 20.0, area.center().y);
        let mv = |pos| vec![egui::Event::PointerMoved(pos)];
        views_frame_with(
            &mut app,
            &ctx,
            press(from),
            &mut labels,
            &mut rects,
            false,
            |_| {},
        );
        for step in 1..=4 {
            let pos = from + (to - from) * (step as f32 / 4.0);
            views_frame_with(
                &mut app,
                &ctx,
                mv(pos),
                &mut labels,
                &mut rects,
                false,
                |_| {},
            );
        }
        views_frame_with(
            &mut app,
            &ctx,
            release(to),
            &mut labels,
            &mut rects,
            false,
            |_| {},
        );
        views_frame_with(
            &mut app,
            &ctx,
            vec![],
            &mut labels,
            &mut rects,
            false,
            |_| {},
        );
        assert_eq!(
            app.views.dock.groups().len(),
            2,
            "the drop on the right edge splits"
        );
        let pane = app.views.panes.iter().find(|p| p.key == key).unwrap();
        assert!(pane.rect.min.x > area.center().x - 1.0, "{:?}", pane.rect);
        assert_eq!(app.views.active_pane().unwrap().key, key);
    }

    #[test]
    fn the_work_area_may_be_empty_and_nothing_targets_it() {
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let keys: Vec<u64> = app.views.panes.iter().map(|p| p.key).collect();
        for key in keys {
            app.close_pane(key);
        }
        assert!(app.views.panes.is_empty());
        app.set_bench(super::workbench::Bench::Beam);
        let ctx = views_context();
        let (mut labels, mut rects) = (Vec::new(), Vec::new());
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        assert!(labels.iter().any(|(t, _)| t == "No view is open."));
        assert!(labels.iter().any(|(t, _)| t == "Open default view"));
        // A click, F and Ctrl+P on an empty work area: nothing to act on, and no panic.
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        // Below the hint's button, which sits in the middle.
        let mut events = click(egui::pos2(640.0, 600.0));
        events.push(key(egui::Key::F, egui::Modifiers::NONE));
        events.push(key(egui::Key::P, egui::Modifiers::COMMAND));
        app_frame(&mut app, &ctx, events);
        assert!(app.views.panes.is_empty());
        let ray = crate::edit::Ray {
            origin: [0.0, 0.0, 1000.0],
            direction: [0.0, 0.0, -1.0],
        };
        assert!(app.creation_hit(ray, false).is_err());
        // The hint's button opens the default view (laid out again after the full frame).
        labels.clear();
        views_frame(&mut app, &ctx, vec![], &mut labels, &mut rects);
        let open = labels
            .iter()
            .find(|(t, _)| t == "Open default view")
            .map(|(_, p)| *p)
            .unwrap_or_else(|| panic!("no open button: {labels:?}"));
        views_frame(&mut app, &ctx, click(open), &mut labels, &mut rects);
        assert_eq!(app.views.panes.len(), 1);
        assert_eq!(app.views.active_pane().unwrap().title, "3D View");
        // Opening a view from the browser on an empty work area opens a pane on it.
        app.close_pane(app.views.active_pane().unwrap().key);
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000001").unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Plan", WorkPlane::default(), 5000.0))
            .unwrap();
        app.browser_action(super::view_panel::BrowserAction::Activate(id));
        assert_eq!(app.views.panes.len(), 1);
        assert_eq!(app.views.active_pane().unwrap().title, "Plan");
    }

    #[test]
    fn focusing_a_pane_installs_its_view_plane() {
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let free = WorkPlane::parallel("xy", -250.0).unwrap();
        app.install_plane(Some(free));
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000001").unwrap();
        let plane = WorkPlane::parallel("xz", 1200.0).unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Elevation", plane, 5000.0))
            .unwrap();
        let free_pane = app.views.active_pane().unwrap().key;
        app.open_pane(Some(id));
        let plan_pane = app.views.active_pane().unwrap().key;
        assert_eq!(app.tools.plane, Some(plane));
        app.focus_pane(free_pane);
        assert_eq!(
            app.tools.plane,
            Some(free),
            "the free work plane comes back"
        );
        app.focus_pane(plan_pane);
        assert_eq!(app.tools.plane, Some(plane));
        // Closing the view's pane gives the free pane its work plane back.
        app.close_pane(plan_pane);
        assert_eq!(app.tools.plane, Some(free));
    }

    #[test]
    fn an_inclined_view_keeps_the_model_work_plane() {
        // The 584 recheck on master: opening a 3D (orbit) view installed its camera plane as
        // the work plane, so a beam started on a grid crossing floated above the grid and dived
        // under the slab. An inclined view keeps the model's work plane, like the default view;
        // a plan or an elevation still installs its own.
        use beamcraft_engine::views::ModelView;
        use beamcraft_engine::work_plane::WorkPlane;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = headless() else { return };
        let free = WorkPlane::parallel("xy", -250.0).unwrap();
        app.install_plane(Some(free));
        let orbit_id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000011").unwrap();
        let orbit = beamcraft_engine::views::orbit_plane([0.0; 3], -0.9, 0.6).unwrap();
        app.views
            .book
            .insert(ModelView::new(orbit_id, "Show grid", orbit, 20_000.0))
            .unwrap();
        let elevation_id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000012").unwrap();
        let elevation = WorkPlane::parallel("xz", 1200.0).unwrap();
        app.views
            .book
            .insert(ModelView::new(elevation_id, "Elevation", elevation, 5000.0))
            .unwrap();
        assert_eq!(
            crate::views::view_kind(app.views.book.get(&orbit_id).unwrap()),
            crate::views::ViewKind::Inclined
        );
        app.open_pane(Some(orbit_id));
        let orbit_pane = app.views.active_pane().unwrap().key;
        assert_eq!(
            app.tools.plane,
            Some(free),
            "the 3D view keeps the model's work plane"
        );
        app.open_pane(Some(elevation_id));
        let elevation_pane = app.views.active_pane().unwrap().key;
        assert_eq!(
            app.tools.plane,
            Some(elevation),
            "an elevation installs its plane"
        );
        app.focus_pane(orbit_pane);
        assert_eq!(
            app.tools.plane,
            Some(free),
            "back on the 3D view, the free work plane comes back"
        );
        app.focus_pane(elevation_pane);
        assert_eq!(app.tools.plane, Some(elevation));
        app.close_pane(elevation_pane);
        assert_eq!(app.tools.plane, Some(free));
        // Switching a pane's view (Ctrl+Tab, the browser) follows the same rule.
        app.activate_view(Some(elevation_id));
        assert_eq!(app.tools.plane, Some(elevation));
        app.activate_view(Some(orbit_id));
        assert_eq!(app.tools.plane, Some(free));
    }

    /// A window on `config_dir`, opened the way a restart opens one: a fresh window on the
    /// render state of an existing one, on a store with no CLI behind it.
    fn reopened(state: &eframe::egui_wgpu::RenderState, config_dir: std::path::PathBuf) -> App {
        let missing = std::env::temp_dir().join("beamcraft-window-test-no-cli");
        App::open(
            &egui::Context::default(),
            Some(state),
            Source {
                store: missing.clone(),
                ifc_source: None,
                workspace: None,
                published: None,
                samples: None,
                actor: None,
                environment: None,
                author: None,
                config_dir: Some(config_dir),
            },
            None,
            Arc::new(crate::stats::Stats::default()),
        )
        .unwrap()
    }

    #[test]
    fn a_window_on_a_fresh_profile_starts_on_the_platform_default() {
        let Some(app) = headless() else { return };
        let dir = std::env::temp_dir().join(format!("bc-camera-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let restarted = reopened(&app.state, dir.clone());
        // No settings file yet: the window starts where its platform starts.
        assert_eq!(restarted.preset, Preset::default());
        assert!(
            session::settings::Settings::load(&dir)
                .unwrap()
                .camera
                .is_none()
        );
        assert!(!dir.join("settings.json").exists(), "a start saves nothing");
        drop(restarted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_side_panel_camera_choice_survives_a_restart() {
        let Some(mut app) = headless() else { return };
        let dir = std::env::temp_dir().join(format!("bc-camera-choice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        app.source.config_dir = Some(dir.clone());
        app.details = true;
        // The radio that differs from the platform default is the interesting one: only a
        // saved choice can beat the platform default after a restart.
        let chosen = if Preset::default() == Preset::Mouse {
            Preset::Trackpad
        } else {
            Preset::Mouse
        };
        let target = match chosen {
            Preset::Mouse => "Mouse",
            Preset::Trackpad => "Trackpad (macOS)",
        };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        let mut frame = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.header(ui);
                    app.ribbon(ui);
                    app.status_bar(ui);
                    app.inspector(ui);
                    app.project_browser(ui);
                    app.details_window(&ctx);
                    egui::CentralPanel::default().show(ui, |_| {});
                },
            );
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        Some((
                            text.galley.text().to_owned(),
                            text.pos + text.galley.size() / 2.0,
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            output.drop_without_applying_deltas();
            labels
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        // The window places itself on the first frame and paints on the next.
        let _ = frame(vec![]);
        let labels = frame(vec![]);
        let radio = labels
            .iter()
            .find(|(text, _)| text == target)
            .unwrap_or_else(|| {
                panic!(
                    "the {target} radio is not on screen; saw {:?}",
                    labels
                        .iter()
                        .map(|(text, _)| text.as_str())
                        .collect::<Vec<_>>()
                )
            })
            .1;
        frame(click(radio));
        frame(vec![]);
        assert_eq!(app.preset, chosen, "the click chose the preset");
        assert_eq!(
            session::settings::Settings::load(&dir).unwrap().camera,
            Some(chosen.stored()),
            "the click was saved"
        );
        // The restart reads the same settings file: a new window comes back on the choice,
        // which beats the platform default it would otherwise start on.
        let restarted = reopened(&app.state, dir.clone());
        assert_eq!(restarted.preset, chosen);
        drop(restarted);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::{Preset, navigation};
    use crate::camera::Camera;

    const KEYS_NONE: (bool, bool) = (false, false);
    const NO_BUTTON: (bool, bool, bool) = (false, false, false);

    /// One `navigation` call with the flat argument list folded into tuples. The test viewport
    /// is 600 points tall, the window's pane at the audit's window size.
    #[allow(clippy::too_many_arguments)] // test wrapper over the already flat mapping
    fn navigate(
        preset: Preset,
        delta: egui::Vec2,
        buttons: (bool, bool, bool),
        ctrl: bool,
        shift: bool,
        distance: f32,
        hovered: bool,
        scroll_y: f32,
        pinch: f32,
        keys: (bool, bool),
        invert: bool,
    ) -> ([f32; 2], [f32; 2], f32) {
        navigation(
            preset, delta, buttons.0, buttons.1, buttons.2, ctrl, shift, distance, 600.0, hovered,
            scroll_y, pinch, keys.0, keys.1, invert,
        )
    }

    /// The zoom argument for key-only input at the given toggle state.
    fn key_zoom(zoom_in: bool, zoom_out: bool, invert: bool) -> f32 {
        navigate(
            Preset::Mouse,
            egui::Vec2::ZERO,
            NO_BUTTON,
            false,
            false,
            1000.0,
            false,
            0.0,
            1.0,
            (zoom_in, zoom_out),
            invert,
        )
        .2
    }

    #[test]
    fn orbit_drag_moves_the_near_surface_with_the_pointer() {
        for preset in [Preset::Mouse, Preset::Trackpad] {
            for delta in [
                egui::vec2(-12.0, 0.0),
                egui::vec2(12.0, 0.0),
                egui::vec2(0.0, -12.0),
                egui::vec2(0.0, 12.0),
            ] {
                let mut camera = Camera::new([0.0; 3], 1000.0, 1.5).unwrap();
                let view = camera.view(1.5).unwrap();
                // A point on the near face of a model centred on the orbit target.
                let point = [
                    view.back[0] * 250.0,
                    view.back[1] * 250.0,
                    view.back[2] * 250.0,
                ];
                let before = view.project(point);
                let (orbit, pan, zoom) = navigate(
                    preset,
                    delta,
                    (preset == Preset::Trackpad, false, preset == Preset::Mouse),
                    preset == Preset::Mouse,
                    false,
                    camera.distance(),
                    true,
                    0.0,
                    1.0,
                    KEYS_NONE,
                    false,
                );
                camera.navigate(orbit, pan, zoom).unwrap();
                let after = camera.view(1.5).unwrap().project(point);
                if delta.x != 0.0 {
                    assert!((after[0] - before[0]) * delta.x > 0.0);
                } else {
                    // Projection uses Y up; pointer events use Y down.
                    assert!((after[1] - before[1]) * delta.y < 0.0);
                }
            }
        }
    }

    #[test]
    fn mouse_left_drag_never_moves_the_camera() {
        let delta = egui::Vec2::new(10.0, -20.0);
        for shift in [false, true] {
            for ctrl in [false, true] {
                let (orbit, pan, zoom) = navigate(
                    Preset::Mouse,
                    delta,
                    (true, false, false),
                    ctrl,
                    shift,
                    1000.0,
                    false,
                    0.0,
                    1.0,
                    KEYS_NONE,
                    false,
                );
                assert_eq!((orbit, pan, zoom), ([0.0; 2], [0.0; 2], 0.0));
            }
        }
    }

    #[test]
    fn orbit_drags_the_front_of_the_model_with_the_pointer_in_both_presets() {
        for preset in [Preset::Mouse, Preset::Trackpad] {
            for delta in [
                egui::vec2(10.0, 0.0),
                egui::vec2(-10.0, 0.0),
                egui::vec2(0.0, 10.0),
                egui::vec2(0.0, -10.0),
            ] {
                let mut camera = Camera::new([0.0; 3], 1000.0, 1.0).unwrap();
                let view = camera.view(1.0).unwrap();
                let [x, y, z, _] = view.back;
                let point = [x * 200.0, y * 200.0, z * 200.0];
                let before = view.project(point);
                let mouse = preset == Preset::Mouse;
                let (orbit, pan, zoom) = navigate(
                    preset,
                    delta,
                    (!mouse, false, mouse),
                    mouse,
                    false,
                    camera.distance(),
                    true,
                    0.0,
                    1.0,
                    KEYS_NONE,
                    false,
                );
                camera.navigate(orbit, pan, zoom).unwrap();
                let after = camera.view(1.0).unwrap().project(point);
                let movement = egui::vec2(after[0] - before[0], before[1] - after[1]);
                assert!(
                    movement.dot(delta) > 0.0,
                    "{preset:?}: pointer {delta:?}, projected motion {movement:?}"
                );
            }
        }
    }

    #[test]
    fn mouse_middle_drag_pans_and_ctrl_middle_drag_orbits() {
        let delta = egui::Vec2::new(10.0, -20.0);
        let (orbit, pan, _) = navigate(
            Preset::Mouse,
            delta,
            (false, false, true),
            false,
            false,
            1000.0,
            false,
            0.0,
            1.0,
            KEYS_NONE,
            false,
        );
        assert_eq!(orbit, [0.0; 2]);
        // The pan factor is the viewport scale 2 tan(π/8) · distance / 600; the constant is
        // not exact in f32.
        let expected = 10.0 * Camera::pan_per_pixel(1000.0, 600.0);
        assert!((pan[0] + expected).abs() < 1e-3, "{pan:?}");
        let expected_y = -20.0 * Camera::pan_per_pixel(1000.0, 600.0);
        assert!((pan[1] - expected_y).abs() < 1e-3, "{pan:?}");
        let (orbit, pan, _) = navigate(
            Preset::Mouse,
            delta,
            (false, false, true),
            true,
            false,
            1000.0,
            false,
            0.0,
            1.0,
            KEYS_NONE,
            false,
        );
        assert!(
            (orbit[0] + 0.08).abs() < 1e-6 && (orbit[1] + 0.16).abs() < 1e-6,
            "{orbit:?}"
        );
        assert_eq!(pan, [0.0; 2]);
    }

    #[test]
    fn a_middle_drag_moves_the_model_exactly_as_far_as_the_pointer() {
        // Issue 562 item 21: a 200-point drag used to move the model ~58% of the way because
        // the pan factor ignored the pane's height. A point on the target plane must travel the
        // dragged distance in screen points, at any zoom.
        let aspect = 1.5;
        for zoom in [0.0f32, -3.0, 3.0] {
            let mut camera = Camera::new([0.0; 3], 12_000.0, aspect).unwrap();
            camera.navigate([0.0, 0.0], [0.0; 2], zoom).unwrap();
            // The anchor below is built with the perspective's field angle (params[0] carries a
            // length under the orthographic window).
            camera.set_projection(false);
            let height = 600.0f32;
            for delta in [
                egui::vec2(200.0, 0.0),
                egui::vec2(-100.0, 0.0),
                egui::vec2(0.0, 150.0),
                egui::vec2(0.0, -80.0),
            ] {
                let view = camera.view(aspect).unwrap();
                // A point at the screen centre offset by the drag, on the plane through the
                // target: under the cursor once the drag has moved the model.
                let ndc = [delta.x / (aspect * height / 2.0), -delta.y / (height / 2.0)];
                let [tan, va, _, _] = view.params;
                let d = camera.distance();
                let point = [
                    view.eye[0] - view.back[0] * d
                        + view.right[0] * ndc[0] * tan * va * d
                        + view.up[0] * ndc[1] * tan * d,
                    view.eye[1] - view.back[1] * d
                        + view.right[1] * ndc[0] * tan * va * d
                        + view.up[1] * ndc[1] * tan * d,
                    view.eye[2] - view.back[2] * d
                        + view.right[2] * ndc[0] * tan * va * d
                        + view.up[2] * ndc[1] * tan * d,
                ];
                let before = view.project(point);
                let (orbit, pan, zoom_step) = navigate(
                    Preset::Mouse,
                    delta,
                    (false, false, true),
                    false,
                    false,
                    camera.distance(),
                    false,
                    0.0,
                    1.0,
                    KEYS_NONE,
                    false,
                );
                camera.navigate(orbit, pan, zoom_step).unwrap();
                let after = camera.view(aspect).unwrap().project(point);
                let moved = egui::vec2(
                    (after[0] - before[0]) * aspect * height / 2.0,
                    (before[1] - after[1]) * height / 2.0,
                );
                assert!(
                    (moved.x - delta.x).abs() < 0.5 && (moved.y - delta.y).abs() < 0.5,
                    "zoom {zoom}: dragged {delta:?}, the model moved {moved:?}"
                );
            }
        }
    }

    #[test]
    fn mouse_scroll_zooms_like_the_trackpad_scroll() {
        let wheel = navigate(
            Preset::Mouse,
            egui::Vec2::ZERO,
            NO_BUTTON,
            false,
            false,
            1000.0,
            true,
            50.0,
            1.0,
            KEYS_NONE,
            false,
        )
        .2;
        let trackpad = navigate(
            Preset::Trackpad,
            egui::Vec2::ZERO,
            NO_BUTTON,
            false,
            false,
            1000.0,
            true,
            50.0,
            1.0,
            KEYS_NONE,
            false,
        )
        .2;
        assert!((wheel - 0.1).abs() < 1e-6, "{wheel}");
        assert_eq!(wheel, trackpad);
    }

    #[test]
    fn shift_turns_the_trackpad_primary_drag_into_a_pan() {
        let delta = egui::Vec2::new(10.0, -20.0);
        let (orbit, pan, _) = navigate(
            Preset::Trackpad,
            delta,
            (true, false, false),
            false,
            false,
            1000.0,
            false,
            0.0,
            1.0,
            KEYS_NONE,
            false,
        );
        assert!(
            (orbit[0] + 0.08).abs() < 1e-6 && (orbit[1] + 0.16).abs() < 1e-6,
            "{orbit:?}"
        );
        assert_eq!(pan, [0.0; 2]);
        // A Shift + primary drag pans exactly like a secondary drag.
        let (_, shifted, _) = navigate(
            Preset::Trackpad,
            delta,
            (true, false, false),
            false,
            true,
            1000.0,
            false,
            0.0,
            1.0,
            KEYS_NONE,
            false,
        );
        let (_, secondary, _) = navigate(
            Preset::Trackpad,
            delta,
            (false, true, false),
            false,
            false,
            1000.0,
            false,
            0.0,
            1.0,
            KEYS_NONE,
            false,
        );
        assert_eq!(shifted, secondary);
    }

    #[test]
    fn the_invert_toggle_flips_only_the_scroll_sign() {
        let scroll = |invert: bool| {
            navigate(
                Preset::Trackpad,
                egui::Vec2::ZERO,
                NO_BUTTON,
                false,
                false,
                1000.0,
                true,
                50.0,
                1.0,
                KEYS_NONE,
                invert,
            )
            .2
        };
        assert!((scroll(false) - 0.1).abs() < 1e-6, "{}", scroll(false));
        assert!((scroll(true) + 0.1).abs() < 1e-6, "{}", scroll(true));
        // Pinch and keys keep their direction under the toggle.
        let pinch = |invert: bool| {
            navigate(
                Preset::Trackpad,
                egui::Vec2::ZERO,
                NO_BUTTON,
                false,
                false,
                1000.0,
                true,
                0.0,
                2.0,
                KEYS_NONE,
                invert,
            )
            .2
        };
        assert!((pinch(false) - std::f32::consts::LN_2).abs() < 1e-6);
        assert!((pinch(true) - std::f32::consts::LN_2).abs() < 1e-6);
        assert!((key_zoom(true, false, false) - 0.25).abs() < 1e-6);
        assert!((key_zoom(true, false, true) - 0.25).abs() < 1e-6);
        assert!(key_zoom(true, true, false).abs() < 1e-6);
        assert!((key_zoom(false, true, false) + 0.25).abs() < 1e-6);
    }

    #[test]
    fn scroll_and_pinch_need_a_hovered_viewport() {
        for preset in [Preset::Mouse, Preset::Trackpad] {
            let (orbit, pan, zoom) = navigate(
                preset,
                egui::Vec2::ZERO,
                NO_BUTTON,
                false,
                false,
                1000.0,
                false,
                50.0,
                2.0,
                KEYS_NONE,
                false,
            );
            assert_eq!((orbit, pan, zoom), ([0.0; 2], [0.0; 2], 0.0));
        }
    }

    #[test]
    fn a_fresh_start_picks_the_preset_of_its_platform() {
        // The default is compile-time platform knowledge: this lane pins the macOS arm,
        // the Windows and Linux lanes pin the mouse arm.
        let expected = if cfg!(target_os = "macos") {
            Preset::Trackpad
        } else {
            Preset::Mouse
        };
        assert_eq!(Preset::default(), expected);
    }

    #[test]
    fn navigation_output_stays_inside_the_camera_bounds() {
        let mut camera = Camera::new([0.0; 3], 100.0, 1.0).unwrap();
        let before = camera.distance();
        // A spread pinch (factor 2) halves the distance through the logarithmic path.
        let (orbit, pan, zoom) = navigate(
            Preset::Trackpad,
            egui::Vec2::ZERO,
            NO_BUTTON,
            false,
            false,
            1000.0,
            true,
            0.0,
            2.0,
            KEYS_NONE,
            false,
        );
        camera.navigate(orbit, pan, zoom).unwrap();
        assert!(
            (camera.distance() - before * 0.5).abs() < 1e-3,
            "{}",
            camera.distance()
        );
        // Untrusted gesture factors are dropped, never propagated into the camera.
        for hostile in [0.0, -2.0, f32::NAN, f32::INFINITY, 1.0e30] {
            let (orbit, pan, zoom) = navigate(
                Preset::Trackpad,
                egui::Vec2::ZERO,
                NO_BUTTON,
                false,
                false,
                1000.0,
                true,
                0.0,
                hostile,
                KEYS_NONE,
                false,
            );
            camera.navigate(orbit, pan, zoom).unwrap();
            assert!(camera.distance().is_finite(), "pinch {hostile}");
        }
        // The same holds for a mouse pan with an absurd pointer delta: the bounded navigate
        // rejects the frame outright.
        let (orbit, pan, zoom) = navigate(
            Preset::Mouse,
            egui::Vec2::new(-1.0e9, 1.0e9),
            (false, false, true),
            false,
            false,
            2e7,
            false,
            0.0,
            1.0,
            KEYS_NONE,
            false,
        );
        assert!(camera.navigate(orbit, pan, zoom).is_err());
        assert!(camera.distance().is_finite(), "mouse pan");
    }

    // ===== issue 584 (items 3, 6, 7): the recheck of the 569/562 visual fixes =====
    use super::App;
    use super::tests::{headless, on_the_menu};

    /// Hands a finished reload to the window, like the tests module's `deliver`.
    fn deliver(app: &mut App, reloaded: crate::source::Reloaded) {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(reloaded).unwrap();
        app.reload_job = Some(rx);
        app.poll_reload();
    }

    /// A full app frame at an arbitrary window size: the labels and text-galley rects it drew
    /// (issue 584 item 7 resizes the window; `app_frame` is fixed at 1280×800). `time`
    /// advances egui's clock, so tooltip delays can elapse across frames.
    fn frame_at_size(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        size: [f32; 2],
        time: f64,
    ) -> (Vec<(String, egui::Pos2)>, Vec<egui::Rect>) {
        let mut eframe_frame = eframe::Frame::_new_kittest();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size[0], size[1]),
                )),
                events,
                time: Some(time),
                ..Default::default()
            },
            |ui| eframe::App::ui(app, ui, &mut eframe_frame),
        );
        let mut labels = Vec::new();
        let mut rects = Vec::new();
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                labels.push((
                    text.galley.text().to_owned(),
                    text.pos + text.galley.size() / 2.0,
                ));
                rects.push(egui::Rect::from_min_size(text.pos, text.galley.size()));
            }
        }
        output.drop_without_applying_deltas();
        (labels, rects)
    }

    /// The strips frame the way `workspace_has_dense_entity_and_snap_strips` drives them: the
    /// panels composed directly, since the headless window shows no model chrome of its own.
    /// Returns the square switch buttons the status strips drew, in paint order: the 20
    /// entity filters first, then the 15 snap switches.
    fn strip_buttons_at_size(
        app: &mut App,
        ctx: &egui::Context,
        size: [f32; 2],
    ) -> Vec<egui::Rect> {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size[0], size[1]),
                )),
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                app.header(ui);
                app.ribbon(ui);
                app.status_bar(ui);
                app.inspector(ui);
                app.project_browser(ui);
                egui::CentralPanel::default().show(ui, |_| {});
            },
        );
        let band_top = size[1] - 60.0;
        let mut buttons = Vec::new();
        for clipped in &output.shapes {
            if let egui::Shape::Rect(rect) = &clipped.shape {
                let r = rect.rect;
                if r.top() >= band_top && r.size() == egui::Vec2::splat(24.0) {
                    buttons.push(r);
                }
            }
        }
        output.drop_without_applying_deltas();
        buttons
    }

    #[test]
    fn the_snap_strip_never_paints_over_the_entity_filters_on_a_narrow_window() {
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        for size in [[900.0, 650.0], [800.0, 600.0]] {
            let buttons = strip_buttons_at_size(&mut app, &ctx, size);
            // The entity strip is always its 20 filters (switches.rs asserts the count); the
            // snap switches follow, what of them the strip's room shows.
            assert!(
                buttons.len() > 20,
                "the status strips drew at {size:?}, drew {}: {buttons:?}",
                buttons.len()
            );
            let (entities, snaps) = buttons.split_at(20);
            let filters_right = entities
                .iter()
                .map(|rect| rect.right())
                .fold(f32::NEG_INFINITY, f32::max);
            let snaps_left = snaps
                .iter()
                .map(|rect| rect.left())
                .fold(f32::INFINITY, f32::min);
            assert!(
                filters_right <= snaps_left,
                "at {size:?} the snap strip starts at {snaps_left} but the filters reach {filters_right}"
            );
        }
    }

    /// What the status strips drew in one frame, composed like `strip_buttons_at_size` but
    /// with input: the square switch buttons in paint order (the 20 entity filters, then the
    /// snap switches the strip shows) and every other rect of the band.
    struct Strips {
        buttons: Vec<egui::Rect>,
        others: Vec<egui::Rect>,
    }

    fn strips_at(
        app: &mut App,
        ctx: &egui::Context,
        size: [f32; 2],
        events: Vec<egui::Event>,
        time: f64,
    ) -> Strips {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size[0], size[1]),
                )),
                events,
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                app.header(ui);
                app.ribbon(ui);
                app.status_bar(ui);
                app.inspector(ui);
                app.project_browser(ui);
                egui::CentralPanel::default().show(ui, |_| {});
            },
        );
        let band_top = size[1] - 60.0;
        let mut buttons = Vec::new();
        let mut others = Vec::new();
        for clipped in &output.shapes {
            match &clipped.shape {
                egui::Shape::Rect(rect) if rect.rect.top() >= band_top => {
                    let r = rect.rect;
                    if r.size() == egui::Vec2::splat(24.0) {
                        buttons.push(r);
                    } else {
                        others.push(r);
                    }
                }
                _ => {}
            }
        }
        output.drop_without_applying_deltas();
        Strips { buttons, others }
    }

    #[test]
    fn the_status_row_stays_below_the_switch_row_at_every_width() {
        // The 584 recheck: the scrolling snap strip reserved the space above its switches
        // rather than where they hang, so the status row climbed 4 px at every width and
        // painted over the snap switches. The rows
        // keep their item spacing apart, at a wide window exactly as before the scroll.
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        for size in [
            [1400.0, 900.0],
            [1100.0, 800.0],
            [900.0, 650.0],
            [800.0, 600.0],
        ] {
            let strips = strips_at(&mut app, &ctx, size, Vec::new(), 0.1);
            assert!(
                strips.buttons.len() > 20,
                "the status strips drew at {size:?}: {:?}",
                strips.buttons
            );
            let switches_bottom = strips
                .buttons
                .iter()
                .map(|rect| rect.bottom())
                .fold(f32::NEG_INFINITY, f32::max);
            let scopes: Vec<_> = strips
                .others
                .iter()
                .filter(|r| r.size() == egui::Vec2::splat(20.0))
                .collect();
            assert_eq!(scopes.len(), 2, "part and assembly scope switches");
            assert!(
                scopes
                    .iter()
                    .all(|r| r.top() - switches_bottom >= 2.0 && r.bottom() <= size[1]),
                "at {size:?} the status row {scopes:?} is under switches that reach {switches_bottom}"
            );
        }
    }

    #[test]
    fn the_plain_wheel_scrolls_the_narrow_snap_strip() {
        // The 584 recheck: the narrow snap strip scrolled only with Shift held, so the plain
        // wheel over it did nothing. The strip has one direction, and the wheel scrolls it.
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        let size = [800.0, 600.0];
        let before = strips_at(&mut app, &ctx, size, Vec::new(), 0.1);
        let snaps_before: Vec<f32> = before.buttons.iter().skip(20).map(|r| r.left()).collect();
        let over = before
            .buttons
            .get(21)
            .map(|rect| rect.center())
            .unwrap_or_else(|| panic!("the snap switches at {size:?}: {:?}", before.buttons));
        let mut after = before;
        for frame in 0..12 {
            let mut events = vec![egui::Event::PointerMoved(over)];
            if frame < 3 {
                events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -60.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            after = strips_at(&mut app, &ctx, size, events, 0.2 + f64::from(frame) * 0.05);
        }
        let snaps_after: Vec<f32> = after.buttons.iter().skip(20).map(|r| r.left()).collect();
        assert_ne!(
            snaps_after, snaps_before,
            "the plain wheel scrolls the narrow snap strip"
        );
    }

    #[test]
    fn hovering_the_narrow_snap_strip_covers_none_of_its_switches() {
        // The 584 recheck: hovering the narrow snap strip grew egui's floating scroll bar
        // over the lower half of the switches it scrolls. Hovering adds nothing over them.
        let Some(mut app) = headless() else { return };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        let size = [800.0, 600.0];
        // What lies over a snap switch without covering it whole (the band's own fill does).
        let over_switches = |strips: &Strips| -> Vec<egui::Rect> {
            let snaps: Vec<egui::Rect> = strips.buttons.iter().skip(20).copied().collect();
            strips
                .others
                .iter()
                .copied()
                .filter(|r| {
                    snaps
                        .iter()
                        .any(|s| r.intersects(*s) && !r.contains_rect(*s))
                })
                .collect()
        };
        let away = strips_at(&mut app, &ctx, size, Vec::new(), 0.1);
        let resting = over_switches(&away);
        let over = away
            .buttons
            .get(21)
            .map(|rect| rect.center())
            .unwrap_or_else(|| panic!("the snap switches at {size:?}: {:?}", away.buttons));
        let mut hovered = away;
        for frame in 0..4 {
            hovered = strips_at(
                &mut app,
                &ctx,
                size,
                vec![egui::Event::PointerMoved(over)],
                0.2 + f64::from(frame) * 0.1,
            );
        }
        let added: Vec<egui::Rect> = over_switches(&hovered)
            .into_iter()
            .filter(|r| !resting.contains(r))
            .collect();
        assert!(
            added.is_empty(),
            "hovering the snap strip paints over its switches: {added:?}"
        );
    }

    #[test]
    fn an_elided_store_path_shows_a_single_tooltip_on_hover() {
        let Some(mut app) = headless() else { return };
        let deep = std::env::temp_dir().join(
            "bc-584-item3/Example Engineering/Shared documents/BeamCraft projects/2026-014 Client project/Warehouse extension/Structural steel/Detailing models/Main building",
        );
        app.source.store = deep.clone();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(crate::app::inter(&ctx));
        on_the_menu(&mut app);
        let (labels, rects) = frame_at_size(&mut app, &ctx, vec![], [1280.0, 800.0], 0.1);
        let footer = labels
            .iter()
            .zip(rects.iter())
            .find(|((text, _), _)| {
                text.contains("Detailing models") || text.contains("bc-584-item3")
            })
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("the store path footer was not drawn"));
        // The pointer parks on the footer; egui shows the tooltip after its 0.5 s hover
        // delay, so the clock advances and the capture frame carries no pointer event. The
        // popup renders a frame after the delay elapses, hence the holding frame.
        let hover = vec![egui::Event::PointerMoved(footer.center())];
        frame_at_size(&mut app, &ctx, hover, [1280.0, 800.0], 0.4);
        frame_at_size(&mut app, &ctx, vec![], [1280.0, 800.0], 0.9);
        let (labels, rects) = frame_at_size(&mut app, &ctx, vec![], [1280.0, 800.0], 1.4);
        // Every tooltip holds the whole path, wrapped, so its galley stands several text rows
        // tall; the footer line never does. The middle segment survives no elision.
        let tooltips = labels
            .iter()
            .zip(rects.iter())
            .filter(|(label, rect)| {
                label.0.contains("2026-014 Client project") && rect.height() > 20.0
            })
            .count();
        assert_eq!(
            tooltips, 1,
            "one tooltip with the full path, drew {tooltips}"
        );
    }

    #[test]
    fn every_create_view_menu_entry_makes_its_view_on_a_real_model() {
        use crate::views::Construction;
        let Some(mut app) = headless() else { return };
        let cli = super::tests::workspace_cli();
        assert!(cli.is_file(), "build beamcraft-cli before native tests");
        let root = std::env::temp_dir().join(format!(
            "bc-every-view-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.to_str().unwrap().to_owned();
        let config = root.join("config");
        let run = |command: &str, args: &[&str]| {
            let out = std::process::Command::new(&cli)
                .arg(command)
                .args(["--store", &store])
                .args(args)
                .env("BEAMCRAFT_CONFIG_DIR", &config)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{command}: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        };
        run(
            "create-grid",
            &[
                "--name",
                "G",
                "--u-expression",
                "0 6000",
                "--u-labels",
                "1 2",
                "--v-expression",
                "0 5000",
                "--v-labels",
                "A B",
            ],
        );
        run("create-level", &["--name", "Ground", "--elevation", "0"]);
        run("create-level", &["--name", "Roof", "--elevation", "4000"]);
        run(
            "create-plate",
            &[
                "--contour",
                "0,0;2000,0;2000,1000;0,1000",
                "--thickness",
                "20",
                "--name",
                "P",
            ],
        );
        // Assembly views need an assembly; the window has no command that makes one yet.
        let assembly = "01990000-0000-7000-8000-00000000a001";
        let plate_id = "01990000-0000-7000-8000-00000000a002";
        run("create-assembly", &["--name", "A1", "--new-id", assembly]);
        run(
            "create-plate",
            &[
                "--contour",
                "3000,0;3500,0;3500,500;3000,500",
                "--thickness",
                "10",
                "--new-id",
                plate_id,
            ],
        );
        run(
            "attach-to-assembly",
            &["--id", plate_id, "--assembly-id", assembly],
        );
        app.source.store = root.clone();
        let reloaded = crate::source::refresh_store(&root, &crate::source::Known::default(), None);
        deliver(&mut app, reloaded);
        let plate = {
            let loaded = app.loaded.as_ref().unwrap();
            loaded.snapshot.elements().first().unwrap().id.to_string()
        };
        assert!(
            !app.grid_scene.query_grids.is_empty(),
            "the grid reached the window"
        );
        let down = |x: f64, y: f64| crate::edit::Ray {
            origin: [x, y, 5000.0],
            direction: [0.0, 0.0, -1.0],
        };
        for (construction, label) in Construction::ALL {
            let before = app.views.book.len();
            // Each entry starts from the free 3D view, where the picks below aim straight down;
            // the view made by the entry before stays open in its own tab.
            app.activate_view(None);
            app.begin_view(construction);
            match construction {
                Construction::Level => app.views.form.level = "Roof".into(),
                Construction::GridAxes => app.views.form.axis = "1".into(),
                _ => {}
            }
            if !matches!(construction, Construction::Level | Construction::GridAxes) {
                app.views.form.name = label.into();
            }
            if matches!(construction, Construction::Part | Construction::Assembly) {
                app.editor.select(crate::edit::ElementInfo {
                    id: if construction == Construction::Assembly {
                        plate_id.to_owned()
                    } else {
                        plate.clone()
                    },
                    kind: "plate".into(),
                    name: "P".into(),
                    translation_mm: [0.0; 3],
                    contour: None,
                });
            }
            let clicks: &[(f64, f64)] = match construction {
                Construction::TwoPoints => &[(100.0, 100.0), (1900.0, 100.0)],
                Construction::ThreePoints => &[(100.0, 100.0), (1900.0, 100.0), (100.0, 900.0)],
                Construction::Surface => &[(500.0, 500.0)],
                Construction::SurfaceEdge => &[(500.0, 500.0), (100.0, 100.0), (1900.0, 100.0)],
                _ => &[],
            };
            for (x, y) in clicks {
                app.view_click(down(*x, *y));
            }
            app.submit_view();
            for _ in 0..600 {
                if app.views.job.is_none() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
                app.poll_view_job();
            }
            assert!(
                matches!(app.views.note, Some(Ok(_))),
                "{label}: {:?}",
                app.views.note
            );
            assert!(app.views.book.len() > before, "{label}: no view was added");
        }
        // Plans for all levels: one plan per level of the project, from the menu's first entry.
        app.tools.definitions.levels = ["Ground", "Roof"]
            .iter()
            .zip([0.0, 4000.0])
            .map(|(name, elevation_mm)| crate::tools::LevelChoice {
                id: (*name).into(),
                name: (*name).into(),
                elevation_mm,
                elements: 0,
            })
            .collect();
        let before = app.views.book.len();
        app.activate_view(None);
        app.plans_for_all_levels();
        for _ in 0..600 {
            if app.views.job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            app.poll_view_job();
        }
        assert!(
            matches!(app.views.note, Some(Ok(_))),
            "{:?}",
            app.views.note
        );
        assert_eq!(app.views.book.len(), before + 2, "a plan for each level");
    }

    #[test]
    fn a_view_that_hides_the_grid_kind_hides_its_snap_targets() {
        use beamcraft_engine::query::pick::SnapKind;
        use beamcraft_model::grid::{DrawnGridLine, Grid, GridFamily};
        use beamcraft_model::id::ElementId;
        let Some(mut app) = headless() else { return };
        let cli = super::tests::workspace_cli();
        assert!(cli.is_file(), "build beamcraft-cli before native tests");
        let root = std::env::temp_dir().join(format!(
            "bc-584-hidden-grid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.to_str().unwrap().to_owned();
        let views_file = format!("{store}.views.usda");
        let run = |command: &str, args: &[&str]| {
            let out = std::process::Command::new(&cli)
                .arg(command)
                .args(["--store", &store])
                .args(args)
                .env(
                    "BEAMCRAFT_CONFIG_DIR",
                    std::env::temp_dir().join("bc-584-cli-config"),
                )
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{command}: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        };
        run(
            "create-plate",
            &[
                "--contour",
                "-500,-500;12500,-500;12500,5500;-500,5500",
                "--thickness",
                "20",
                "--thickness-side",
                "bottom",
                "--name",
                "SLAB",
            ],
        );
        run(
            "save-view",
            &[
                "--file",
                &views_file,
                "--name",
                "Hide grid",
                "--yaw",
                "-0.9",
                "--pitch",
                "0.6",
                "--span",
                "20000",
                "--hidden-kinds",
                "grid",
                "--default",
                "true",
            ],
        );
        app.source.store = root.clone();
        let reloaded = crate::source::refresh_store(&root, &crate::source::Known::default(), None);
        deliver(&mut app, reloaded);
        let book = crate::views::load(&root).unwrap();
        app.views.baseline = book.clone();
        app.views.book = book;
        let hide = app
            .views
            .book
            .views()
            .iter()
            .find(|view| view.name == "Hide grid")
            .cloned()
            .unwrap_or_else(|| panic!("the saved view was not in the book"));
        assert!(
            !hide.shows_kind(beamcraft_engine::ElementKind::Grid),
            "the saved view hides the grid kind"
        );
        // The window opens the default view: its plane camera, the scene origin and reach.
        let extent = {
            let loaded = app.loaded.as_ref().unwrap();
            let [a, b, c] = loaded.summary.min;
            let [d, e, f] = loaded.summary.max;
            ((d - a).hypot(e - b).hypot(f - c) * 2.0).max(1000.0)
        };
        let origin = app.view_origin();
        let camera = crate::camera::Camera::from_view(&hide, origin, extent).unwrap();
        let pane = app.views.active_pane_mut().unwrap();
        pane.view = Some(hide.id);
        pane.camera = camera;
        // The drawn grid of the repro store, the same lines the window's grid job loads.
        app.grid_scene.query_grids = vec![Grid {
            id: ElementId::parse("01990000-0000-7000-8000-000000004001").unwrap(),
            name: "Main".into(),
            translation_mm: [0.0, 0.0],
            orientation_zw: [0.0, 1.0],
            u: GridFamily::Drawn(vec![DrawnGridLine {
                axis_id: ElementId::parse("01990000-0000-7000-8000-000000004002").unwrap(),
                label: "B".into(),
                start_mm: [-2000.0, 5000.0],
                end_mm: [14000.0, 5000.0],
            }]),
            v: GridFamily::Drawn(vec![DrawnGridLine {
                axis_id: ElementId::parse("01990000-0000-7000-8000-000000004003").unwrap(),
                label: "2".into(),
                start_mm: [6000.0, -2000.0],
                end_mm: [6000.0, 7000.0],
            }]),
        }];
        app.set_bench(super::workbench::Bench::Beam);
        for kind in SnapKind::ALL {
            app.selection
                .set_snap(kind, kind == SnapKind::GridIntersection);
        }
        let view = app
            .views
            .active_pane()
            .unwrap()
            .camera
            .view(app.aspect())
            .unwrap();
        let local = std::array::from_fn(|i| ([6000., 5000., 0.][i] - origin[i]) as f32);
        let [x, y, _] = view.project(local);
        let ray = crate::edit::ray_through(&view, [x, y], origin).unwrap();
        let (point, kind) = app.creation_hit(ray, false).unwrap();
        assert!(
            !matches!(
                kind,
                Some(SnapKind::GridIntersection | SnapKind::GridLine | SnapKind::GridEnd)
            ),
            "the view hides the grid but the Beam tool snapped {kind:?} at {point:?}"
        );
        // The control: the free 3D view with the same camera still snaps to the grid, so the
        // assertion above proves the view gate and not a broken setup.
        app.views.active_pane_mut().unwrap().view = None;
        let (point, kind) = app.creation_hit(ray, false).unwrap();
        assert_eq!(
            kind,
            Some(SnapKind::GridIntersection),
            "the free view snaps to 2/B, snapped {kind:?} at {point:?}"
        );
        assert!(
            point
                .iter()
                .zip([6000., 5000., 0.])
                .all(|(a, b)| (a - b).abs() < 10.0),
            "the snap lands on the 2/B intersection, got {point:?}"
        );
    }

    #[test]
    fn a_face_on_view_snaps_to_midpoints_at_any_depth() {
        // The PR 958 remark: in a saved orthographic view the bolt tool found no midpoint on a
        // plate edge. A face-on view searched edges at any depth but vertices and midpoints
        // only on its own plane, so a plan above the plate, or a view plane through the
        // origin, offered none. They now snap like the edge and land on the view plane.
        use beamcraft_engine::query::pick::SnapKind;
        let Some(mut app) = headless() else { return };
        let cli = super::tests::workspace_cli();
        assert!(cli.is_file(), "build beamcraft-cli before native tests");
        let root = std::env::temp_dir().join(format!(
            "bc-958-face-on-snap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.to_str().unwrap().to_owned();
        let views_file = format!("{store}.views.usda");
        let run = |command: &str, args: &[&str]| {
            let out = std::process::Command::new(&cli)
                .arg(command)
                .args(["--store", &store])
                .args(args)
                .env(
                    "BEAMCRAFT_CONFIG_DIR",
                    std::env::temp_dir().join("bc-958-cli-config"),
                )
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{command}: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        };
        run(
            "create-plate",
            &[
                "--contour",
                "0,0;2000,0;2000,1000;0,1000",
                "--thickness",
                "20",
                "--name",
                "PL",
            ],
        );
        for (name, plane) in [
            ("Plan above", &["--parallel", "xy", "--offset", "3000"][..]),
            ("Face on", &["--yaw", "-0.9", "--pitch", "0.6"][..]),
        ] {
            let mut args = vec![
                "--file",
                &views_file,
                "--name",
                name,
                "--span",
                "4000",
                "--projection",
                "orthographic",
            ];
            args.extend_from_slice(plane);
            run("save-view", &args);
        }
        app.source.store = root.clone();
        let reloaded = crate::source::refresh_store(&root, &crate::source::Known::default(), None);
        deliver(&mut app, reloaded);
        let book = crate::views::load(&root).unwrap();
        app.views.baseline = book.clone();
        app.views.book = book;
        app.set_bench(super::workbench::Bench::Bolt);
        for kind in SnapKind::ALL {
            app.selection.set_snap(kind, true);
        }
        let views: Vec<_> = app.views.book.views().to_vec();
        for view in views {
            app.browser_action(super::view_panel::BrowserAction::Activate(view.id));
            let origin = app.view_origin();
            let camera = app
                .views
                .active_pane()
                .unwrap()
                .camera
                .view(app.aspect())
                .unwrap();
            // The middle of the plate's top front edge.
            let local = std::array::from_fn(|i| ([1000.0, 0.0, 20.0][i] - origin[i]) as f32);
            let [x, y, _] = camera.project(local);
            let ray = crate::edit::ray_through(&camera, [x, y], origin).unwrap();
            let (point, kind) = app.creation_hit(ray, false).unwrap();
            assert_eq!(
                kind,
                Some(SnapKind::Midpoint),
                "{}: snapped {kind:?} at {point:?}",
                view.name
            );
            assert!(
                view.plane.to_local(point).unwrap()[2].abs() < 1e-6,
                "{}: the midpoint lands on the view plane, got {point:?}",
                view.name
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_turned_plan_snaps_to_every_corner_it_shows() {
        // A plan installs its plane as the work plane. Orbited, it used to snap only to points
        // lying on that plane, so copy, bolts and view picks found no corner of the model.
        use beamcraft_engine::query::pick::SnapKind;
        let Some(mut app) = headless() else { return };
        let cli = super::tests::workspace_cli();
        let root = app
            .source
            .config_dir
            .as_ref()
            .unwrap()
            .join("turned-plan-snap");
        std::fs::create_dir(&root).unwrap();
        let store = root.to_str().unwrap().to_owned();
        let out = std::process::Command::new(&cli)
            .args([
                "create-plate",
                "--store",
                &store,
                "--contour",
                "0,0;2000,0;2000,1000;0,1000",
                "--thickness",
                "20",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        let reloaded = crate::source::refresh_store(&root, &crate::source::Known::default(), None);
        deliver(&mut app, reloaded);
        let plane = beamcraft_engine::work_plane::WorkPlane::parallel("xy", 1500.0).unwrap();
        let id = beamcraft_model::id::Uuid7::parse("019a7bf0-0000-7000-8000-000000000001").unwrap();
        let plan = beamcraft_engine::views::ModelView::new(id, "View 1500+", plane, 8000.0);
        app.views.book.insert(plan.clone()).unwrap();
        app.views.active_pane_mut().unwrap().set_view(Some(&plan));
        app.tools.plane = Some(plane);
        let origin = app.view_origin();
        for (orthographic, turn) in [(true, 0.0), (false, 0.0), (false, 1.4), (false, -1.4)] {
            let mut camera = crate::camera::Camera::new([1000.0, 500.0, 0.0], 6000.0, 1.6).unwrap();
            camera.navigate([0.0, turn], [0.0; 2], 0.0).unwrap();
            camera.set_projection(orthographic);
            let pane = app.views.active_pane_mut().unwrap();
            pane.camera = camera;
            assert_eq!(app.flat_pick_plane(), None);
            let view = camera.view(app.aspect()).unwrap();
            let ray_to = |target: [f64; 3]| {
                let local = std::array::from_fn(|i| (target[i] - origin[i]) as f32);
                let [x, y, _] = view.project(local);
                crate::edit::ray_through(&view, [x, y], origin).unwrap()
            };
            let corner = [2000.0, 0.0, 20.0];
            let (point, kind) = app.creation_hit(ray_to(corner), false).unwrap();
            assert_eq!(kind, Some(SnapKind::Vertex), "{orthographic} {turn}");
            assert!(
                point.iter().zip(corner).all(|(a, b)| (a - b).abs() < 1e-6),
                "{point:?}"
            );
        }
    }

    #[test]
    fn a_grid_crossing_snapped_in_a_3d_view_lies_on_the_grid() {
        // The 584 recheck on master: the 3D view "Show grid" (saved by --yaw/--pitch, its plane
        // through the origin) became the work plane on a double click, and the Beam tool's
        // grid-intersection snap at 2/B lifted the crossing onto that inclined plane: it read
        // (6000.0, 5000.0, 273.3), a beam floated above the slab and dived under it. Opened
        // through the browser, the 3D view keeps the model's work plane and the snap lies on
        // the grid; a plan still installs its own plane and snaps there.
        use beamcraft_engine::query::pick::SnapKind;
        use beamcraft_model::grid::{DrawnGridLine, Grid, GridFamily};
        use beamcraft_model::id::ElementId;
        let Some(mut app) = headless() else { return };
        let cli = super::tests::workspace_cli();
        assert!(cli.is_file(), "build beamcraft-cli before native tests");
        let root = std::env::temp_dir().join(format!(
            "bc-recheck-3d-snap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.to_str().unwrap().to_owned();
        let views_file = format!("{store}.views.usda");
        let run = |command: &str, args: &[&str]| {
            let out = std::process::Command::new(&cli)
                .arg(command)
                .args(["--store", &store])
                .args(args)
                .env(
                    "BEAMCRAFT_CONFIG_DIR",
                    std::env::temp_dir().join("bc-recheck-cli-config"),
                )
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{command}: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        };
        run(
            "create-plate",
            &[
                "--contour",
                "-500,-500;12500,-500;12500,5500;-500,5500",
                "--thickness",
                "20",
                "--thickness-side",
                "bottom",
                "--name",
                "SLAB",
            ],
        );
        for (name, plane) in [
            ("Show grid", &["--yaw", "-0.9", "--pitch", "0.6"][..]),
            ("Plan", &["--parallel", "xy", "--offset", "0"][..]),
        ] {
            let mut args = vec!["--file", &views_file, "--name", name, "--span", "20000"];
            args.extend_from_slice(plane);
            run("save-view", &args);
        }
        app.source.store = root.clone();
        let reloaded = crate::source::refresh_store(&root, &crate::source::Known::default(), None);
        deliver(&mut app, reloaded);
        let book = crate::views::load(&root).unwrap();
        app.views.baseline = book.clone();
        app.views.book = book;
        let view_named = |app: &App, name: &str| {
            app.views
                .book
                .views()
                .iter()
                .find(|view| view.name == name)
                .cloned()
                .unwrap_or_else(|| panic!("the saved view {name} was not in the book"))
        };
        let show = view_named(&app, "Show grid");
        assert_eq!(
            crate::views::view_kind(&show),
            crate::views::ViewKind::Inclined
        );
        // The drawn grid of the repro store, the same lines the window's grid job loads.
        app.grid_scene.query_grids = vec![Grid {
            id: ElementId::parse("01990000-0000-7000-8000-000000004001").unwrap(),
            name: "Main".into(),
            translation_mm: [0.0, 0.0],
            orientation_zw: [0.0, 1.0],
            u: GridFamily::Drawn(vec![DrawnGridLine {
                axis_id: ElementId::parse("01990000-0000-7000-8000-000000004002").unwrap(),
                label: "B".into(),
                start_mm: [-2000.0, 5000.0],
                end_mm: [14000.0, 5000.0],
            }]),
            v: GridFamily::Drawn(vec![
                DrawnGridLine {
                    axis_id: ElementId::parse("01990000-0000-7000-8000-000000004003").unwrap(),
                    label: "2".into(),
                    start_mm: [6000.0, -2000.0],
                    end_mm: [6000.0, 7000.0],
                },
                DrawnGridLine {
                    axis_id: ElementId::parse("01990000-0000-7000-8000-000000004004").unwrap(),
                    label: "3".into(),
                    start_mm: [9000.0, -2000.0],
                    end_mm: [9000.0, 7000.0],
                },
            ]),
        }];
        app.set_bench(super::workbench::Bench::Beam);
        for kind in SnapKind::ALL {
            app.selection
                .set_snap(kind, kind == SnapKind::GridIntersection);
        }
        // Aims a click at a world point through the active pane's camera.
        let snap_ray = |app: &App, target: [f64; 3]| {
            let origin = app.view_origin();
            let view = app
                .views
                .active_pane()
                .unwrap()
                .camera
                .view(app.aspect())
                .unwrap();
            let local = std::array::from_fn(|i| (target[i] - origin[i]) as f32);
            let [x, y, _] = view.project(local);
            crate::edit::ray_through(&view, [x, y], origin).unwrap()
        };
        // The double click on the 3D view in the browser.
        app.browser_action(super::view_panel::BrowserAction::Activate(show.id));
        assert_eq!(app.views.active(), Some(show.id));
        assert_eq!(
            app.tools.plane, None,
            "the 3D view keeps the model's work plane (world XY)"
        );
        let (point, kind) = {
            let ray = snap_ray(&app, [6000., 5000., 0.]);
            app.creation_hit(ray, false).unwrap()
        };
        assert_eq!(
            kind,
            Some(SnapKind::GridIntersection),
            "snapped at {point:?}"
        );
        assert!(
            point
                .iter()
                .zip([6000., 5000., 0.])
                .all(|(a, b)| (a - b).abs() < 1.0),
            "the 3D view snaps 2/B on the grid, got {point:?}"
        );
        // Issue 611: the cursor is the pick ray's hit on the slab's top face, so its z keeps
        // a ±2⁻³⁹ residue whose sign changes run to run. The crossing snap adopted it, the
        // saved beam carried it, and the status line printed `-0.0`. The snap must store the
        // exact height, a positive zero.
        assert_eq!(
            point,
            [6000.0, 5000.0, 0.0],
            "the snapped 2/B crossing kept the pick's height residue: {point:?}"
        );
        assert_eq!(
            point[2].total_cmp(&0.0),
            std::cmp::Ordering::Equal,
            "the stored height must be a positive zero, got {point:?}"
        );
        // The real clicks of the issue: start on 2/B, end on 3/B, the member committed to
        // the store by the real command, its stored axis points inspected by the real CLI.
        let out = std::process::Command::new(&cli)
            .arg("define-profile")
            .args(["--store", &store, "--width", "100", "--height", "200"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        let profile =
            beamcraft_json::decode(&out.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
        app.tools.member.profile = Some(
            profile
                .get("definition")
                .unwrap()
                .get("digest")
                .unwrap()
                .string()
                .unwrap()
                .into(),
        );
        let start_ray = snap_ray(&app, [6000., 5000., 0.]);
        app.place_beam(start_ray);
        assert!(
            matches!(
                &app.tool_note,
                Some(Ok(note))
                    if note == "Start (6000.0, 5000.0, 0.0) mm. Pick the end point."
            ),
            "the status line must read the exact start without a sign on zero: {:?}",
            app.tool_note
        );
        let end_ray = snap_ray(&app, [9000., 5000., 0.]);
        app.place_beam(end_ray);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.job.is_some() && std::time::Instant::now() < deadline {
            app.poll_commit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.job.is_none(), "the member commit timed out");
        assert!(app.last_commit_ok, "{:?}", app.tool_note);
        let out = std::process::Command::new(&cli)
            .arg("inspect-elements")
            .args(["--store", &store])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        let inspected =
            beamcraft_json::decode(&out.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
        let members = inspected.get("members").unwrap().array().unwrap();
        assert_eq!(members.len(), 1);
        let axis = members[0].get("axis_points_mm").unwrap().array().unwrap();
        assert_eq!(axis.len(), 2, "{inspected:?}");
        for (entry, expected) in axis
            .iter()
            .zip([[6000.0, 5000.0, 0.0], [9000.0, 5000.0, 0.0]])
        {
            let stored = std::array::from_fn(|i| entry.array().unwrap()[i].float().unwrap());
            assert_eq!(
                stored, expected,
                "the stored axis point carries a height residue"
            );
            assert_eq!(
                stored[2].total_cmp(&0.0),
                std::cmp::Ordering::Equal,
                "the stored height must be a positive zero, got {stored:?}"
            );
        }
        // The control: a plan still installs its plane, and snaps on it.
        let plan = view_named(&app, "Plan");
        app.browser_action(super::view_panel::BrowserAction::Activate(plan.id));
        assert_eq!(
            app.tools.plane,
            Some(plan.plane),
            "a plan installs its plane"
        );
        let (point, kind) = {
            let ray = snap_ray(&app, [6000., 5000., 0.]);
            app.creation_hit(ray, false).unwrap()
        };
        assert_eq!(
            kind,
            Some(SnapKind::GridIntersection),
            "snapped at {point:?}"
        );
        assert!(
            point
                .iter()
                .zip([6000., 5000., 0.])
                .all(|(a, b)| (a - b).abs() < 1.0),
            "the plan snaps 2/B on its plane, got {point:?}"
        );
    }

    #[test]
    fn a_point_text_never_prints_a_negative_zero() {
        // Issue 611: the pick-ray residue -2⁻³⁹ mm, rounded to the status line's one
        // decimal, printed as `-0.0`. Whatever rounds to that decimal shows without a
        // sign; a genuinely negative tenth keeps its `-0.1`.
        use super::PointText;
        assert_eq!(
            PointText([6000.0, 5000.0, -1.8189894035458565e-12]).to_string(),
            "(6000.0, 5000.0, 0.0) mm"
        );
        assert_eq!(
            PointText([0.0, -0.0, 0.04]).to_string(),
            "(0.0, 0.0, 0.0) mm"
        );
        assert_eq!(
            PointText([0.0, 0.0, -0.06]).to_string(),
            "(0.0, 0.0, -0.1) mm"
        );
    }

    #[test]
    fn ctrl_reference_anchors_offset_creation_without_placing_first() {
        let Some(mut app) = headless() else { return };
        app.set_bench(super::workbench::Bench::Column);
        assert!(app.beam_mode);
        let ray = crate::edit::Ray {
            origin: [1000.0, 2000.0, 1000.0],
            direction: [0.0, 0.0, -1.0],
        };
        app.set_ctrl_reference(ray, false);
        assert_eq!(app.ctrl_reference, Some([1000.0, 2000.0, 0.0]));
        assert!(
            app.job.is_none(),
            "Ctrl+click sets ref without placing column"
        );

        // Aim +500 mm along +X with typed distance 500 mm: resolves at (1500, 2000, 0).
        app.distance_input = "500".into();
        app.distance_aim = Some([2500.0, 2000.0, 0.0]);
        let (pt, _) = app.creation_hit(ray, false).unwrap();
        assert!((pt[0] - 1500.0).abs() < 1e-6);
        assert!((pt[1] - 2000.0).abs() < 1e-6);
        assert!(pt[2].abs() < 1e-6);
    }

    #[test]
    fn ctrl_m_moves_only_the_selected_column_end_by_a_signed_axis_offset() {
        let mut app = headless().expect("a native or software adapter is required");
        let store = app.source.config_dir.clone().unwrap().join("column-point");
        std::fs::create_dir(&store).unwrap();
        app.source.store = store.clone();
        let cli = crate::app::tests::workspace_cli();
        let run = |args: &[&str]| {
            let out = std::process::Command::new(&cli)
                .args(args)
                .arg("--store")
                .arg(&store)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            beamcraft_json::decode(&out.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        let profile = run(&["define-profile", "--width", "100", "--height", "100"]);
        let digest = profile
            .get("definition")
            .unwrap()
            .get("digest")
            .unwrap()
            .string()
            .unwrap();
        run(&[
            "create-member",
            "--kind",
            "column",
            "--start",
            "100,200,0",
            "--end",
            "100,200,3000",
            "--profile-digest",
            digest,
        ]);
        let before = run(&["inspect-elements"]);
        let member = &before.get("members").unwrap().array().unwrap()[0];
        app.editor
            .select_id(member.get("element_id").unwrap().string().unwrap().into());
        app.editor.select_axis_point(
            crate::edit::MemberAxis {
                points: [[100., 200., 0.], [100., 200., 3000.]],
                translation_mm: [0.; 3],
                orientation_xyzw: [0., 0., 0., 1.],
            },
            crate::edit::AxisEnd::End,
        );
        let ctx = egui::Context::default();
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        ctx.run_ui(
            egui::RawInput {
                events: vec![key(egui::Key::M, egui::Modifiers::COMMAND)],
                ..Default::default()
            },
            |ui| app.selection_shortcuts(ui.ctx()),
        )
        .drop_without_applying_deltas();
        assert_eq!(
            app.two_point.as_ref().and_then(|t| t.from),
            Some([100., 200., 3000.])
        );
        ctx.run_ui(
            egui::RawInput {
                events: vec![
                    egui::Event::Text("Z-800".into()),
                    key(egui::Key::Enter, egui::Modifiers::NONE),
                ],
                ..Default::default()
            },
            |ui| app.construction_keyboard(ui.ctx()),
        )
        .drop_without_applying_deltas();
        assert!(app.edit_job.is_some(), "{:?}", app.edit_note);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.edit_job.is_some() && std::time::Instant::now() < deadline {
            app.poll_edit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let after = run(&["inspect-elements"]);
        let member = &after.get("members").unwrap().array().unwrap()[0];
        let axis = member.get("axis_points_mm").unwrap().array().unwrap();
        for (point, expected) in axis.iter().zip([[100., 200., 0.], [100., 200., 2200.]]) {
            let xyz: [f64; 3] = std::array::from_fn(|i| point.array().unwrap()[i].float().unwrap());
            assert_eq!(xyz, expected);
        }
        assert_eq!(
            before
                .get("snapshot")
                .unwrap()
                .get("elements")
                .unwrap()
                .array()
                .unwrap()[0]
                .get("placement_mm")
                .unwrap(),
            after
                .get("snapshot")
                .unwrap()
                .get("elements")
                .unwrap()
                .array()
                .unwrap()[0]
                .get("placement_mm")
                .unwrap()
        );
    }

    #[test]
    fn move_and_copy_arm_snapping_for_first_and_second_points() {
        let Some(mut app) = headless() else { return };
        app.editor
            .select_id("019a7bf0-0000-7000-8000-000000000001".into());
        app.set_bench(super::workbench::Bench::Move);
        assert_eq!(
            app.two_point.as_ref().map(|t| t.kind),
            Some(crate::edit::EditKind::Move)
        );
        assert_eq!(app.two_point.as_ref().and_then(|t| t.from), None);
        assert!(
            app.picking_point(),
            "Move arms snap picking for the 1st point"
        );

        app.accept_two_point([100.0, 200.0, 0.0]);
        assert_eq!(
            app.two_point.as_ref().and_then(|t| t.from),
            Some([100.0, 200.0, 0.0])
        );
        assert!(
            app.picking_point(),
            "Move keeps snap picking active for the 2nd point"
        );

        app.set_bench(super::workbench::Bench::Copy);
        assert_eq!(
            app.two_point.as_ref().map(|t| t.kind),
            Some(crate::edit::EditKind::Copy)
        );
        assert!(
            app.picking_point(),
            "Copy arms snap picking for the 1st point"
        );

        app.set_bench(super::workbench::Bench::Select);
        assert_eq!(app.two_point, None);
    }

    #[test]
    fn ortho_key_and_ctrl_enter_chain_place_column_at_exact_offset_and_esc_clears() {
        let Some(mut app) = headless() else { return };
        app.set_bench(super::workbench::Bench::Column);
        assert!(app.beam_mode);
        let ctx = egui::Context::default();

        // `O` toggles orthogonal mode in construction keyboard handling.
        assert!(!app.selection.orthogonal);
        let send_events = |app: &mut App, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let output = ctx.run_ui(raw, |ui| {
                app.construction_keyboard(ui.ctx());
            });
            output.drop_without_applying_deltas();
        };
        send_events(
            &mut app,
            vec![
                egui::Event::Key {
                    key: egui::Key::O,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Key {
                    key: egui::Key::O,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert!(app.selection.orthogonal, "`O` toggles Ortho ON");

        // Ortho constrains cursor aim to dominant +X axis from a reference point.
        app.set_ctrl_reference(
            crate::edit::Ray {
                origin: [1000.0, 2000.0, 1000.0],
                direction: [0.0, 0.0, -1.0],
            },
            false,
        );
        assert_eq!(app.ctrl_reference, Some([1000.0, 2000.0, 0.0]));
        let (ortho_pt, _) = app
            .creation_hit(
                crate::edit::Ray {
                    origin: [2000.0, 2120.0, 1000.0],
                    direction: [0.0, 0.0, -1.0],
                },
                false,
            )
            .unwrap();
        assert!((ortho_pt[0] - 2000.0).abs() < 1e-6);
        assert!((ortho_pt[1] - 2000.0).abs() < 1e-6);

        // Chained offset: aim +X, type 500, Ctrl+Enter -> ctrl_reference advances to (1500, 2000, 0) without placing.
        app.beam_hover = Some([2000.0, 2000.0, 0.0]);
        send_events(
            &mut app,
            vec![
                egui::Event::Text("500".into()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                },
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                },
            ],
        );
        assert_eq!(app.ctrl_reference, Some([1500.0, 2000.0, 0.0]));
        assert!(app.distance_input.is_empty());
        assert!(app.job.is_none(), "Ctrl+Enter chains without placing");

        // Second leg: aim +Y, type 400, Enter -> places column start at (1500, 2400, 0) and clears ref.
        app.beam_hover = Some([1500.0, 3000.0, 0.0]);
        send_events(
            &mut app,
            vec![
                egui::Event::Text("400".into()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(app.ctrl_reference, None);
        assert_eq!(app.tools.member.start, ["1500", "2400", "0"]);

        // Esc drops a pending temporary reference without placing anything.
        app.ctrl_reference = Some([1000.0, 2000.0, 0.0]);
        app.distance_input = "250".into();
        app.distance_aim = Some([2000.0, 2000.0, 0.0]);
        app.handle_escape();
        assert_eq!(app.ctrl_reference, None);
        assert!(app.distance_input.is_empty());
        assert_eq!(app.distance_aim, None);
        assert!(app.job.is_none());
    }

    #[test]
    fn grid_line_supports_ctrl_reference_and_typed_offsets() {
        let Some(mut app) = headless() else { return };
        app.set_bench(super::workbench::Bench::Grid);
        app.grid_line.click = Some(false);
        app.set_ctrl_reference(
            crate::edit::Ray {
                origin: [1000.0, 2000.0, 1000.0],
                direction: [0.0, 0.0, -1.0],
            },
            false,
        );
        assert_eq!(app.ctrl_reference, Some([1000.0, 2000.0, 0.0]));
        app.member_cursor = Some([2500.0, 2000.0, 0.0]);
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            events: vec![
                egui::Event::Text("500".into()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            app.construction_keyboard(ui.ctx());
        });
        output.drop_without_applying_deltas();
        assert_eq!(app.grid_line.points[0], ["1500", "2000"]);
        assert_eq!(app.grid_line.click, Some(true));
        assert_eq!(app.ctrl_reference, None);
    }

    #[test]
    fn profile_catalogue_defines_reads_metadata_and_selects_profile() {
        let mut app = headless().expect("a graphics adapter is required");
        let root = app.source.config_dir.clone().unwrap();
        let store = root.join("model");
        std::fs::create_dir(&store).unwrap();
        app.source.store = store;
        app.reload_job = None;
        app.start_define_profile();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while (app.profile_catalog.running() || app.reload_job.is_some())
            && std::time::Instant::now() < deadline
        {
            app.poll_profile_catalog();
            app.poll_reload();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!app.profile_catalog.running() && app.reload_job.is_none());
        let digest = app
            .tools
            .member
            .profile
            .clone()
            .expect("the profile should be selected");
        let defs = &app.tools.definitions;
        let meta = defs
            .profile_meta
            .get(&digest)
            .expect("profile metadata populated");
        assert_eq!(meta.designation, "I-300x150");
        assert_eq!(meta.family, "i_shape");
        assert!(!meta.from_environment);
        assert!(
            meta.parameters_mm
                .iter()
                .any(|(k, v)| k == "h" && (*v - 300.0).abs() < 1e-6)
        );

        app.open_profile_catalog(super::profile_catalog::ProfileTarget::MemberTool);
        assert!(app.profile_catalog.open);
        app.apply_profile_selection(digest.clone());
        assert_eq!(app.tools.member.profile.as_deref(), Some(digest.as_str()));

        app.open_profile_catalog(super::profile_catalog::ProfileTarget::Properties);
        app.apply_profile_selection(digest.clone());
        assert_eq!(app.props.form.profile.as_deref(), Some(digest.as_str()));

        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn view_representation_toggles_between_full_and_simplified_in_form_and_scene() {
        let Some(mut app) = headless() else { return };
        super::tests::deliver(&mut app, super::tests::refreshed(2));
        let mut view = beamcraft_engine::views::ModelView::new(
            beamcraft_model::id::Uuid7::from_bytes([
                0, 0, 0, 0, 0, 0, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 1,
            ])
            .unwrap(),
            "Fast 3D",
            beamcraft_engine::work_plane::WorkPlane::default(),
            beamcraft_engine::views::DEFAULT_SPAN_MM,
        );
        let view_id = view.id;
        app.views.book.insert(view.clone()).unwrap();
        if let Some(pane) = app.views.active_pane_mut() {
            pane.set_view(Some(&view));
        }
        assert_eq!(
            app.views.active_representation(),
            beamcraft_engine::Representation::Full
        );

        let mut form = crate::views::Form::from_view(&view);
        assert_eq!(form.representation, beamcraft_engine::Representation::Full);
        form.representation = beamcraft_engine::Representation::Simplified;
        app.write_view(view_id, &form).unwrap();

        assert_eq!(
            app.views.book.get(&view_id).unwrap().representation,
            beamcraft_engine::Representation::Simplified
        );
        assert_eq!(
            app.views.active_representation(),
            beamcraft_engine::Representation::Simplified
        );
        assert_eq!(
            app.views.shown_representation,
            beamcraft_engine::Representation::Simplified
        );
        view = app.views.book.get(&view_id).unwrap().clone();
        let snap = &app.loaded.as_ref().unwrap().snapshot;
        let simplified_scene =
            crate::scene::Scene::from_snapshot(snap, view.representation).unwrap();
        assert_eq!(simplified_scene.counts().1, 2);
    }
}
