// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The window side of the V12 model views: the browser, the view panel in the inspector, view
//! construction by picking in the model, activation and the 3D/plane toggle, and opening,
//! focusing and closing the view panes of the work area. Everything here is display state: the
//! model is never written, and the engine admits every view before it is kept.

use super::App;
use super::workbench::Bench;
use crate::camera::Camera;
use crate::panes::{RenderTarget, ViewPane};
use crate::theme;
use crate::views::{
    AxisBatch, Construction, Direction, Form, MAX_WINDOWS, Picking, SideChoice, Subject,
};
use beamcraft_engine::RenderMode;
use beamcraft_engine::views::{self, AxisPick, ModelView, PartSide, Projection};
use beamcraft_engine::work_plane::WorkPlane;
use beamcraft_model::id::Uuid7;
use std::sync::mpsc::TryRecvError;

pub(super) fn fresh_id() -> Result<Uuid7, String> {
    beamcraft_host::ids::IdSource::system()
        .next_id()
        .map_err(|_| "no view identity could be made".to_owned())
}

/// A labelled text field: the label has a fixed width so the fields of a panel line up, and
/// the field takes the rest of the row.
fn text(ui: &mut egui::Ui, label: &str, value: &mut String) {
    crate::kit::prop_text_edit(
        ui,
        label,
        egui::TextEdit::singleline(value).char_limit(crate::views::FIELD),
    );
}

/// Slack left at the end of a row that fills the panel (the kit's).
const FIT: f32 = crate::kit::FIT;

/// One property row of the properties grid (the kit's).
fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    crate::kit::prop_row(ui, label, add);
}

/// A collapsible group of the properties grid (the kit's group bar).
fn section(ui: &mut egui::Ui, title: &str, open: bool, add: impl FnOnce(&mut egui::Ui)) {
    let _ = crate::kit::section(ui, "view", title, open, add);
}

/// One tab of the project browser: its icon, and its name beside the icon while it is the
/// active tab, so the row stays narrow.
fn browser_tab(ui: &mut egui::Ui, icon: theme::Icon, label: &str, active: bool) -> egui::Response {
    let palette = theme::Palette::current(ui);
    let font = egui::FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, palette.text);
    let width = if active { 40.0 + galley.size().x } else { 32.0 };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 4, palette.head);
    }
    let ink = if active { palette.text } else { palette.muted };
    theme::paint_icon(
        ui.painter(),
        egui::Rect::from_center_size(
            rect.left_center() + egui::vec2(16.0, -1.0),
            egui::Vec2::splat(18.0),
        ),
        icon,
        ink,
    );
    if active {
        ui.painter().galley(
            egui::pos2(
                rect.left() + 30.0,
                rect.center().y - galley.size().y / 2.0 - 1.0,
            ),
            galley,
            palette.text,
        );
        ui.painter().rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                egui::pos2(rect.right() - 4.0, rect.bottom()),
            ),
            1,
            palette.link,
        );
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, active, label));
    response.on_hover_text(label)
}

/// A small icon button of a browser row, shown under the pointer.
/// A 3D camera frame as a 3D view stores it, as Tekla keeps a 3D view: on the ground plane XY
/// under the camera's centre, with the camera's heading and tilt as the view's rotations about
/// Z and X. The camera stays exactly as it was, and the view's depth limit then cuts parallel
/// to the ground and the grids instead of square to the line of sight. `None` for a frame
/// whose right axis is not level (no turntable camera makes one).
pub(crate) fn spatial_frame(camera: &WorkPlane) -> Option<(WorkPlane, [f64; 2])> {
    let [rx, ry, rz] = camera.x();
    let [ux, uy, uz] = camera.y();
    if rz.abs() > 1e-6 {
        return None;
    }
    let z = ry.atan2(rx);
    let (sz, cz) = z.sin_cos();
    let x = uz.atan2(-sz * ux + cz * uy);
    let [ox, oy, _] = camera.origin();
    let plane = WorkPlane::new([ox, oy, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).ok()?;
    Some((plane, [z, x]))
}

/// Whether `view` is a 3D view: built on a plane its camera is tilted away from.
pub(crate) fn is_spatial(view: &ModelView) -> bool {
    view.rotation_rad[1].abs() > 1e-9
}

fn small_icon(ui: &mut egui::Ui, icon: theme::Icon, tip: &str) -> egui::Response {
    let palette = theme::Palette::current(ui);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 3, palette.select);
    }
    theme::paint_icon(
        ui.painter(),
        rect.shrink(3.0),
        icon,
        if response.hovered() {
            palette.text
        } else {
            palette.muted
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    response.on_hover_text(tip)
}

/// The number of views under a browser node, as a small rounded count at the end of its row.
fn count_pill(ui: &mut egui::Ui, count: usize) {
    let palette = theme::Palette::current(ui);
    let text = count.to_string();
    let galley = ui
        .painter()
        .layout_no_wrap(text, egui::FontId::proportional(10.5), palette.muted);
    let size = egui::vec2((galley.size().x + 10.0).max(18.0), 16.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, 8, palette.head);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, palette.muted);
}

/// What one row of the project browser shows.
#[derive(Default)]
struct BrowserRow<'a> {
    icon: Option<theme::Icon>,
    name: &'a str,
    selected: bool,
    open: bool,
    favorite: bool,
    temporary: bool,
    default: bool,
}

/// One row: the icon, the name, and on the right the marks of the view (default house,
/// favourite star, temporary clock, open dot).
fn browser_row(ui: &mut egui::Ui, row: BrowserRow<'_>) -> egui::Response {
    let palette = theme::Palette::current(ui);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(
            (ui.available_width() - crate::kit::FIT).max(40.0),
            crate::kit::ROW_HEIGHT,
        ),
        egui::Sense::click_and_drag(),
    );
    let painter = ui.painter();
    if row.selected {
        painter.rect_filled(rect, 3, palette.select);
    } else if response.hovered() {
        painter.rect_filled(rect, 3, palette.head);
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            3,
            egui::Stroke::new(1.0, palette.link),
            egui::StrokeKind::Inside,
        );
    }
    // An open view carries an accent bar at its left edge, the way an open tab is marked, and a
    // bold accent name, so it stands apart from a selection, which is only a fill.
    if row.open {
        painter.rect_filled(
            egui::Rect::from_min_size(
                rect.left_top() + egui::vec2(0.0, 3.0),
                egui::vec2(3.0, rect.height() - 6.0),
            ),
            1,
            palette.link,
        );
    }
    let centre = |x: f32| egui::pos2(x, rect.center().y);
    let ink = if row.selected {
        palette.text
    } else {
        palette.muted
    };
    if let Some(icon) = row.icon {
        theme::paint_icon(
            painter,
            egui::Rect::from_center_size(centre(rect.left() + 14.0), egui::Vec2::splat(16.0)),
            icon,
            ink,
        );
    }
    let mut right = rect.right() - 6.0;
    let mut mark = |icon: theme::Icon, colour: egui::Color32| {
        theme::paint_icon(
            painter,
            egui::Rect::from_center_size(centre(right - 6.0), egui::Vec2::splat(12.0)),
            icon,
            colour,
        );
        right -= 16.0;
    };
    if row.favorite {
        mark(theme::Icon::Star, palette.link);
    }
    if row.temporary {
        mark(theme::Icon::Recent, palette.muted);
    }
    let colour = if row.open {
        palette.link
    } else if row.temporary && !row.selected {
        palette.muted
    } else {
        palette.text
    };
    let family = if row.open {
        theme::bold_family()
    } else {
        egui::FontFamily::Proportional
    };
    painter
        .with_clip_rect(egui::Rect::from_min_max(
            rect.min,
            egui::pos2(right - 2.0, rect.max.y),
        ))
        .text(
            egui::pos2(rect.left() + 28.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            row.name,
            egui::FontId::new(12.0, family),
            colour,
        );
    let mut hint = row.name.to_owned();
    if row.default {
        hint.push_str(" — the default view");
    }
    if row.temporary {
        hint.push_str(" — temporary, not saved");
    }
    if row.open {
        hint.push_str(" — open");
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, row.selected, &hint));
    response.on_hover_text(hint)
}

fn axis_combo(ui: &mut egui::Ui, id: &str, label: &str, value: &mut AxisPick) {
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(id)
            .selected_text(value.as_str())
            .show_ui(ui, |ui| {
                for pick in [
                    AxisPick::None,
                    AxisPick::First,
                    AxisPick::Last,
                    AxisPick::All,
                ] {
                    ui.selectable_value(value, pick, pick.as_str());
                }
            });
    });
}

impl App {
    /// The display origin of the loaded scene, model millimetres.
    pub(super) fn view_origin(&self) -> [f64; 3] {
        self.loaded
            .as_ref()
            .map_or([0.0; 3], |l| l.summary.origin_mm)
    }

    /// The scene diagonal, the reach of an orthographic eye.
    fn view_extent(&self) -> f32 {
        self.loaded
            .as_ref()
            .map_or(1000.0, |l| scene_reach(&l.summary))
    }

    /// The camera the default view opens on when it was saved with its own target (an orbit
    /// or any user-drawn anchor): its own, as a double click opens any other view, at the scene
    /// `origin` with `reach` (the shown scene's when `None`). `None` for a default view on a
    /// derived anchor (the window's own "3D View"), which is fitted to its first scene instead,
    /// and when the book has no default view.
    pub(super) fn default_view_camera(
        &self,
        origin: [f64; 3],
        reach: Option<f32>,
    ) -> Option<Result<Camera, crate::Error>> {
        let view = self
            .default_view_id()
            .and_then(|id| self.views.book.get(&id))?;
        if crate::camera::derived_anchor(&view.plane) {
            return None;
        }
        Some(Camera::from_view(
            view,
            origin,
            reach.unwrap_or_else(|| self.view_extent()),
        ))
    }

    pub(super) fn view_note(&mut self, result: Result<String, String>) {
        self.views.note = Some(result);
    }

    /// Writes the book beside the store, merged with what the file holds now (issue 569
    /// item 3); a failure is a note. The window takes the merged book and makes it the new
    /// baseline, so the views it never touched follow the file from here on. Returns the names
    /// of the views the window changed that another process changed too: the merge kept the
    /// other process's fields there. A source file keeps no views file beside it: the window
    /// of a received IFC writes nothing, so the session's views stay in memory only (issue
    /// 614).
    pub(super) fn persist_views(&mut self) -> Vec<String> {
        if self.source.read_only() {
            self.view_note(Ok(
                "Views are kept in memory only: this window shows a read-only IFC file.".into(),
            ));
            return Vec::new();
        }
        match crate::views::persist_merging(
            &self.source.store,
            &self.views.book,
            &self.views.baseline,
        ) {
            Ok((merged, shared)) => {
                self.views.book = merged.clone();
                self.views.baseline = merged;
                self.reconcile_panes_with_book();
                shared
            }
            Err(e) => {
                self.view_note(Err(e));
                Vec::new()
            }
        }
    }

    /// Takes the views file as the book, keeping this session's temporary views: the file
    /// also serves the CLI headlessly, and a scene that came from another process usually
    /// carries its view changes with it (issue 569 item 3). A store the window has not
    /// written views beside yet has no file: nothing to adopt, and an empty read must not
    /// take the book for deleted. A failure is a note; so is a file that would drop a
    /// session temporary view — the session's temporary views always survive an adoption,
    /// the same clash the persist merge refuses loudly (the review on the 1111 batch).
    pub(crate) fn adopt_views_file(&mut self) {
        if !crate::views::session_path(&self.source.store).exists() {
            return;
        }
        match crate::views::load(&self.source.store) {
            Ok(mut book) => {
                let temporary: Vec<ModelView> = self
                    .views
                    .book
                    .views()
                    .iter()
                    .filter(|v| v.temporary)
                    .cloned()
                    .collect();
                for view in temporary {
                    if let Err(e) = book.insert(view) {
                        self.view_note(Err(e.to_string()));
                        return;
                    }
                }
                self.views.baseline = book.clone();
                self.views.book = book;
                self.reconcile_panes_with_book();
            }
            Err(e) => self.view_note(Err(e)),
        }
    }

    /// Re-anchors the open panes to the book after an adoption or a persist merge swapped it
    /// under them (the review on the 1111 batch): a pane whose view the new book no longer
    /// holds re-anchors to the default view instead of dangling as a silent free view, and a
    /// surviving view's pane takes the book's render mode, grid guides and name, which
    /// `activate_view` never re-reads for the same id.
    fn reconcile_panes_with_book(&mut self) {
        let default = self.default_view_id();
        let default_view = default
            .as_ref()
            .and_then(|id| self.views.book.get(id).cloned());
        let origin = self.view_origin();
        let extent = self.view_extent();
        for pane in &mut self.views.panes {
            let Some(id) = pane.view else { continue };
            match self.views.book.get(&id) {
                Some(view) => {
                    pane.mode = view.render_mode;
                    pane.grids = view.grids_visible;
                    pane.title = view.name.clone();
                }
                None => match default_view.as_ref() {
                    Some(view) => {
                        pane.view = default;
                        pane.title = view.name.clone();
                        pane.mode = view.render_mode;
                        pane.grids = view.grids_visible;
                        if let Ok(camera) = Camera::from_view(view, origin, extent) {
                            pane.camera = camera;
                        }
                    }
                    None => {
                        pane.view = None;
                        pane.title = "3D view".to_owned();
                    }
                },
            }
        }
        self.views
            .open
            .retain(|id| self.views.book.get(id).is_some());
    }

    /// The default view's identity: the view a model opens on, and the one that stands for
    /// "no particular view" (`None`) wherever a view is asked for.
    pub(crate) fn default_view_id(&self) -> Option<Uuid7> {
        self.views.book.default_view().map(|v| v.id)
    }

    /// A model always has a default view. When the book has none (a new model, or a file from
    /// before the default existed) a "3D View" is made from the first pane's camera and saved.
    pub(crate) fn ensure_default_view(&mut self) {
        if self.views.book.default_view().is_some() {
            return;
        }
        let origin = self.view_origin();
        let (plane, span, orthographic) = self
            .views
            .active_pane()
            .and_then(|p| {
                p.camera
                    .frame(origin)
                    .ok()
                    .map(|(plane, span)| (plane, span, p.camera.is_orthographic()))
            })
            .unwrap_or((
                WorkPlane::default(),
                beamcraft_engine::views::DEFAULT_SPAN_MM,
                false,
            ));
        let id = match fresh_id() {
            Ok(id) => id,
            Err(e) => return self.view_note(Err(e)),
        };
        let name = self.views.book.unique_name("3D View", &[]);
        let (plane, rotation) = spatial_frame(&plane).unwrap_or((plane, [0.0; 2]));
        let mut view = ModelView::new(id, &name, plane, span);
        view.rotation_rad = rotation;
        view.projection = if orthographic {
            Projection::Orthographic
        } else {
            Projection::Perspective
        };
        view.is_default = true;
        match self.views.book.insert(view) {
            Ok(()) => {
                self.persist_views();
            }
            Err(e) => self.view_note(Err(e.to_string())),
        }
    }

    /// Puts the first pane, which opens as a free camera, on the default view.
    pub(crate) fn adopt_default_view(&mut self) {
        let Some(mut view) = self.views.book.default_view().cloned() else {
            return;
        };
        // A default view saved before 3D views sat on the ground plane stood square to its
        // camera, so its depth limit cut across the line of sight: it moves onto the ground
        // plane with the same camera.
        if !is_spatial(&view)
            && view.rotation_rad == [0.0; 2]
            && crate::views::view_kind(&view) == crate::views::ViewKind::Inclined
            && let Some((plane, rotation)) = spatial_frame(&view.plane)
        {
            view.plane = plane;
            view.rotation_rad = rotation;
            if self.views.book.update(view.clone()).is_ok() {
                self.persist_views();
            }
        }
        if let Some(pane) = self.views.panes.iter_mut().find(|p| p.view.is_none()) {
            pane.mode = view.render_mode;
            pane.grids = view.grids_visible;
            pane.set_view(Some(&view));
        }
        if !self.views.open.contains(&view.id) {
            self.views.open.push(view.id);
        }
    }

    /// Whether showing `view` installs its plane as the input frame. A plan and an elevation or
    /// section do. The default view and an inclined view leave the model's work plane as it is:
    /// a 3D view has no plane of its own to work on, and an orbit camera's plane is only the
    /// direction it looks along (the 584 recheck on master: a beam started on a grid crossing
    /// in a 3D view floated 273 mm above the grid and dived under the slab). An inclined plane
    /// to work on is installed through the Work plane section (three points, a picked face).
    fn installs_plane(view: &ModelView) -> bool {
        !view.is_default
            && !is_spatial(view)
            && crate::views::view_kind(view) != crate::views::ViewKind::Inclined
    }

    /// The input frame a view installs: its plane, when [`Self::installs_plane`] says so.
    fn input_plane_of(view: &ModelView) -> Option<Option<WorkPlane>> {
        Self::installs_plane(view).then_some(Some(view.plane))
    }

    /// Shows `id`, or the default view for `None`: a pane that shows it already is focused;
    /// otherwise the active pane switches to it, and with no pane open one opens. The camera of a
    /// view opened before comes back as the user left it; its render mode, grid guides, hidden
    /// kinds and, for a plan or an elevation, plane (the input frame) come from the view.
    pub(crate) fn activate_view(&mut self, id: Option<Uuid7>) {
        let default = self.default_view_id();
        let id = id.or(default);
        if self.views.active_pane().is_some_and(|p| p.view == id) {
            return;
        }
        if let Some(key) = self
            .views
            .panes
            .iter()
            .rev()
            .find(|p| p.view == id)
            .map(|p| p.key)
        {
            self.focus_pane(key);
            return;
        }
        if self.views.panes.is_empty() {
            self.open_pane(id);
            return;
        }
        let input = self.tools.plane;
        let Some((current, camera, mode, grids)) = self
            .views
            .active_pane()
            .map(|p| (p.view, p.camera, p.mode, p.grids))
        else {
            return;
        };
        // Free: a pane that keeps the model's work plane (no view, the default view or an
        // inclined one), whose plane is the one to restore when a free view comes back.
        let leaving_free = current.is_none()
            || current == default
            || current
                .and_then(|id| self.views.book.get(&id))
                .is_some_and(|view| !Self::installs_plane(view));
        match current {
            Some(current) => {
                self.views.cameras.insert(current, camera);
            }
            None => {
                if let Some(pane) = self.views.active_pane_mut() {
                    pane.spatial = Some((camera, mode, grids));
                }
            }
        }
        if let Some(pane) = self.views.active_pane_mut() {
            pane.toggled = None;
        }
        match id.and_then(|id| self.views.book.get(&id).cloned()) {
            Some(view) => {
                let camera = match self.views.cameras.get(&view.id) {
                    Some(camera) => Ok(*camera),
                    None => Camera::from_view(&view, self.view_origin(), self.view_extent()),
                };
                let camera = match camera {
                    Ok(camera) => camera,
                    Err(e) => {
                        self.view_note(Err(e.to_string()));
                        return;
                    }
                };
                if let Some(pane) = self.views.active_pane_mut() {
                    pane.camera = camera;
                    pane.mode = view.render_mode;
                    pane.grids = view.grids_visible;
                    pane.set_view(Some(&view));
                }
                if !self.views.open.contains(&view.id) {
                    self.views.open.push(view.id);
                }
                match Self::input_plane_of(&view) {
                    Some(plane) => {
                        if leaving_free {
                            self.views_input = Some(input);
                        }
                        self.install_plane(plane);
                    }
                    None => {
                        if let Some(plane) = self.views_input.take() {
                            self.install_plane(plane);
                        }
                    }
                }
                self.tool_note = None;
            }
            None => {
                if let Some(pane) = self.views.active_pane_mut() {
                    pane.set_view(None);
                    if let Some((camera, mode, grids)) = pane.spatial.take() {
                        pane.camera = camera;
                        pane.mode = mode;
                        pane.grids = grids;
                    }
                }
                if let Some(plane) = self.views_input.take() {
                    self.install_plane(plane);
                    self.tool_note = None;
                }
            }
        }
        if self.views.shown != self.views.active_hidden()
            || self.views.shown_representation != self.views.active_representation()
        {
            self.recolour();
        }
    }

    /// Ctrl+P, as in Tekla: a plane view (its camera fixed on the view plane) switches to 3D,
    /// where it orbits; a 3D camera looks straight at the active view's plane (or the work
    /// plane). Pressed again, the camera from before comes back.
    pub(crate) fn toggle_view_plane(&mut self) {
        // Every press says what it did, so a press that reached another pane than the one
        // looked at is seen at once.
        let three_d = "3D: Ctrl + wheel-button drag rotates. Ctrl+P looks at the plane again.";
        let plane_note = "Plane: looking straight at the view plane. Ctrl+P returns to 3D.";
        if let Some(pane) = self.views.active_pane_mut()
            && let Some(previous) = pane.toggled.take()
        {
            pane.camera = previous;
            let note = if previous.is_aligned() {
                plane_note
            } else {
                three_d
            };
            self.view_note(Ok(note.into()));
            return;
        }
        let Some(camera) = self.views.active_pane().map(|p| p.camera) else {
            return;
        };
        if camera.is_aligned() {
            if let Some(pane) = self.views.active_pane_mut() {
                pane.toggled = Some(pane.camera);
                pane.camera = camera.orbiting();
            }
            self.view_note(Ok(three_d.into()));
            return;
        }
        let origin = self.view_origin();
        let plane = self
            .views
            .active_view()
            .filter(|v| !v.is_default)
            .map(|v| v.plane)
            .or(self.tools.plane)
            .unwrap_or_default();
        let span = camera.frame(origin).map_or(10_000.0, |(_, s)| s);
        match Camera::aligned_to(plane, origin, span, self.view_extent()) {
            Ok(aligned) => {
                if let Some(pane) = self.views.active_pane_mut() {
                    pane.toggled = Some(pane.camera);
                    pane.camera = aligned;
                }
                self.view_note(Ok(plane_note.into()));
            }
            Err(e) => self.view_note(Err(e.to_string())),
        }
    }

    /// One of the six directional cameras about the current target; the input plane stays.
    pub(crate) fn orient_view(&mut self, direction: Direction) {
        let Some(camera) = self.views.active_pane().map(|p| p.camera) else {
            return;
        };
        let origin = self.view_origin();
        let Ok((frame, span)) = camera.frame(origin) else {
            return;
        };
        let aligned = direction.plane(frame.origin()).and_then(|plane| {
            Camera::aligned_to(plane, origin, span, self.view_extent()).map_err(|e| e.to_string())
        });
        match aligned {
            Ok(aligned) => {
                if let Some(pane) = self.views.active_pane_mut() {
                    if pane.toggled.is_none() {
                        pane.toggled = Some(pane.camera);
                    }
                    pane.camera = aligned;
                }
            }
            Err(e) => self.view_note(Err(e)),
        }
    }

    /// A form for a new view of `construction` that starts from the active pane's camera: its
    /// height, and for the current camera also its projection, render mode and grids.
    fn camera_form(&self, construction: Construction) -> Form {
        let mut form = Form {
            construction,
            name: self.views.book.next_default_name(),
            ..Form::default()
        };
        let pane = self
            .views
            .active_pane()
            .map(|p| (p.camera, p.mode, p.grids));
        if let Some((camera, _, _)) = pane
            && let Ok((_, span)) = camera.frame(self.view_origin())
        {
            form.span = format!("{}", span.round().max(1.0));
        }
        if construction == Construction::CurrentCamera
            && let Some((camera, mode, grids)) = pane
        {
            form.projection = if camera.is_orthographic() {
                Projection::Orthographic
            } else {
                Projection::Perspective
            };
            form.mode = mode;
            form.grids = grids;
        }
        form
    }

    /// The pane whose camera the form is editing, resolved by the subject: a browser click
    /// opens a saved view's form without activating its pane, and the height must track that
    /// view's own pane, not whichever pane happens to be active. A saved view no pane shows
    /// has no live camera, and the field keeps the saved value.
    fn subject_pane(&self) -> Option<&crate::panes::ViewPane> {
        match self.views.subject {
            Subject::SavedView(id) => self.views.panes.iter().rev().find(|p| p.view == Some(id)),
            Subject::FreeView(key) => self.views.panes.iter().find(|p| Some(p.key) == key),
            Subject::NewView => self.views.active_pane(),
        }
    }

    /// That pane's current visible height, from its camera. The panel's height field follows
    /// this while it is not being edited, so the form never holds a height the user has
    /// zoomed away from and Apply cannot re-zoom the viewport with it.
    fn live_span(&self) -> Option<String> {
        let (_, span) = self.subject_pane()?.camera.frame(self.view_origin()).ok()?;
        Some(format!("{}", span.round().max(1.0)))
    }

    /// Opens the view panel on a new view built by `construction`; the constructions that pick
    /// in the model start picking at once, and Apply creates the view.
    pub(crate) fn begin_view(&mut self, construction: Construction) {
        self.set_bench(Bench::View);
        if self.bench != Bench::View {
            self.view_note(Err("Wait for the running command to finish.".into()));
            return;
        }
        let mut form = self.camera_form(construction);
        if matches!(construction, Construction::GridAxes | Construction::Level) {
            form.name = match construction {
                Construction::Level => "Plan".into(),
                _ => "Grid".into(),
            };
        }
        self.views.form = form;
        self.views.subject = Subject::NewView;
        self.views.picking = (construction.picks() > 0).then(|| Picking {
            construction,
            ..Picking::default()
        });
    }

    /// Creates a plan view for every level of the project in one step, named "Plan <level>".
    /// Without levels it opens the Levels panel and says why, instead of an empty form.
    pub(crate) fn plans_for_all_levels(&mut self) {
        if self.tools.definitions.levels.is_empty() {
            self.set_bench(Bench::Levels);
            self.tool_note = Some(Err(
                "No levels yet. Create the levels first, then make their plans.".into(),
            ));
            return;
        }
        self.begin_view(Construction::Level);
        if self.bench != Bench::View {
            return;
        }
        self.views.form.levels = Some(AxisPick::All);
        self.submit_view();
    }

    /// Opens the view panel on an existing view; Apply updates it.
    pub(crate) fn edit_view(&mut self, id: Uuid7) {
        let Some(form) = self.views.book.get(&id).map(Form::from_view) else {
            return;
        };
        // The bench stays while another command runs (`set_bench`); the panel then stays shut.
        self.set_bench(Bench::View);
        if self.bench != Bench::View {
            return;
        }
        self.views.form = form;
        self.views.use_shown.clear();
        self.views.subject = Subject::SavedView(id);
        self.views.picking = None;
    }

    /// Shows the active pane's view in the panel: its properties, or the free 3D view's display.
    /// A panel that already shows that view (or that free pane) is left as it is, so unsaved edits
    /// in the form survive another empty click.
    pub(crate) fn show_view_properties(&mut self) {
        let pane = self.views.active_pane().map(|p| p.key);
        let active = self.views.active();
        let same = self.bench == Bench::View
            && match (self.views.subject, active) {
                (Subject::SavedView(shown), Some(id)) => shown == id,
                (Subject::FreeView(shown), None) => shown == pane,
                _ => false,
            };
        if same {
            return;
        }
        match active {
            Some(id) => self.edit_view(id),
            None => {
                self.set_bench(Bench::View);
                if self.bench != Bench::View {
                    return;
                }
                self.views.form = self.camera_form(Construction::CurrentCamera);
                self.views.picking = None;
                self.views.subject = Subject::FreeView(pane);
            }
        }
    }

    /// The point a view pick takes for `ray`: snapped like a creation point, and on the picked
    /// face for the edge of a surface view.
    fn view_point(&self, ray: crate::edit::Ray) -> Option<[f64; 3]> {
        let point = self.creation_hit(ray, false).ok().map(|(p, _)| p)?;
        match self.views.picking.as_ref().and_then(|p| p.face) {
            Some(face) => {
                let n = face.normal();
                let o = face.origin();
                let d: f64 = point
                    .iter()
                    .zip(o)
                    .zip(n)
                    .map(|((p, o), n)| (p - o) * n)
                    .sum();
                let [x, y, z] = point;
                let [a, b, c] = n;
                Some([x - a * d, y - b * d, z - c * d])
            }
            None => Some(point),
        }
    }

    /// One click while a view pick runs: a face, then points. The last pick fills the plane;
    /// Apply builds the view.
    pub(crate) fn view_click(&mut self, ray: crate::edit::Ray) {
        let Some(mut picking) = self.views.picking.clone() else {
            return;
        };
        let needs_face = matches!(
            picking.construction,
            Construction::Surface | Construction::SurfaceEdge
        ) && picking.face.is_none();
        if needs_face {
            let Some(loaded) = &self.loaded else { return };
            match views::surface_plane(
                &loaded.snapshot,
                self.views.active_view(),
                ray.origin,
                ray.direction,
                None,
            ) {
                Ok(face) => picking.face = Some(face),
                Err(e) => {
                    self.view_note(Err(format!("{e} Pick a planar face.")));
                    return;
                }
            }
        } else {
            match self.view_point(ray) {
                Some(point) => picking.points.push(point),
                None => {
                    self.view_note(Err("Aim at the model or the work plane.".into()));
                    return;
                }
            }
        }
        if picking.done() < picking.construction.picks() {
            self.views.picking = Some(picking);
            self.views.note = None;
            return;
        }
        match self.picked_plane(&picking) {
            Ok(plane) => {
                self.views.form.plane = plane;
                self.views.form.picked = true;
                self.views.picking = None;
                self.view_note(Ok("Picked. Review the properties and press Apply.".into()));
            }
            Err(e) => {
                // A degenerate last point is dropped; the earlier points stay.
                picking.undo();
                self.views.picking = Some(picking);
                self.view_note(Err(format!("{e} Pick a different point.")));
            }
        }
    }

    fn picked_plane(&self, picking: &Picking) -> Result<WorkPlane, String> {
        let input = self.tools.plane.unwrap_or_default();
        let plane = match (picking.construction, picking.points.as_slice()) {
            (Construction::TwoPoints, [a, b]) => views::two_points_in_plane(*a, *b, input),
            (Construction::ThreePoints, [a, b, c]) => views::three_points(*a, *b, *c),
            (Construction::Surface, []) => {
                return picking.face.ok_or_else(|| "pick a face".to_owned());
            }
            (Construction::SurfaceEdge, [a, b]) => {
                let face = picking.face.ok_or_else(|| "pick a face".to_owned())?;
                let x: Vec<f64> = b.iter().zip(a).map(|(b, a)| b - a).collect();
                let [x0, x1, x2] = <[f64; 3]>::try_from(x).map_err(|_| "bad edge".to_owned())?;
                let [n0, n1, n2] = face.normal();
                WorkPlane::new(
                    *a,
                    [x0, x1, x2],
                    [n1 * x2 - n2 * x1, n2 * x0 - n0 * x2, n0 * x1 - n1 * x0],
                )
            }
            _ => return Err("the view needs more picks".into()),
        };
        plane.map_err(|e| e.to_string())
    }

    /// Builds or updates the views the form describes and keeps them.
    pub(crate) fn submit_view(&mut self) {
        if self.views.job.is_some() {
            return;
        }
        // An environment filter the form names comes into the model first.
        for o in self.views.form.overrides.clone() {
            if let Err(e) = self.adopt_filter(&o.filter) {
                return self.view_note(Err(e));
            }
        }
        if self.views.picking.is_some() {
            self.view_note(Err("Pick the points in the model first.".into()));
            return;
        }
        let updating = self.views.form.id;
        let result = match updating {
            Some(id) => self.update_view_from_form(id),
            None => self.create_views_from_form(),
        };
        match result {
            Ok(Some(note)) => {
                let shared = self.persist_views();
                // The form reloads from the merged view, so it shows what another process
                // changed meanwhile and a later Apply cannot write the stale values back (the
                // 584 recheck on master).
                if let Some(id) = updating
                    && self.views.book.get(&id).is_some()
                {
                    self.edit_view(id);
                }
                if !matches!(self.views.note, Some(Err(_))) {
                    let note = if shared.is_empty() {
                        note
                    } else {
                        let names: Vec<String> =
                            shared.iter().map(|name| format!("“{name}”")).collect();
                        format!(
                            "{note} Kept what another process changed meanwhile in {}.",
                            names.join(", ")
                        )
                    };
                    self.view_note(Ok(note));
                }
            }
            Ok(None) => {}
            Err(e) => self.view_note(Err(e)),
        }
    }

    /// Applies the form to its view and, when that view is one of several selected in the
    /// browser, the same changes to every other selected view. Every view is checked before
    /// any is written, so a change one of them refuses changes none.
    fn update_view_from_form(&mut self, id: Uuid7) -> Result<Option<String>, String> {
        let form = self.views.form.clone();
        let baseline = self
            .views
            .book
            .get(&id)
            .map(Form::from_view)
            .ok_or_else(|| "the view is gone".to_owned())?;
        let others: Vec<Uuid7> = if self.views.selected.contains(&id) {
            self.views
                .selected
                .iter()
                .filter(|other| **other != id)
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        let mut writes = vec![(id, form.clone())];
        for other in others {
            let Some(view) = self.views.book.get(&other) else {
                continue;
            };
            let mut target = Form::from_view(view);
            form.carry_changes(&baseline, &mut target, &self.views.use_shown);
            writes.push((other, target));
        }
        // A trial on a copy of the book: a change one view refuses writes none of them.
        let mut trial = self.views.book.clone();
        for (other, target) in &writes {
            let mut view = trial
                .get(other)
                .cloned()
                .ok_or_else(|| "the view is gone".to_owned())?;
            let name = view.name.clone();
            view.plane = target.plane;
            target
                .apply_edits(&mut view)
                .and_then(|()| trial.update(view).map_err(|e| e.to_string()))
                .map_err(|e| format!("{name}: {e}"))?;
        }
        let count = writes.len();
        for (other, target) in writes {
            self.write_view(other, &target)?;
        }
        // The form reloads from the saved view, so Apply leaves it clean (issue 569 item 20):
        // the dirty flag and the row dots compare the form's text with the view's.
        self.edit_view(id);
        Ok(Some(if count > 1 {
            format!("{count} views were updated; the model is unchanged.")
        } else {
            "The view was updated; the model is unchanged.".into()
        }))
    }

    /// Writes `form` into the view `id` and brings every pane on it up to date.
    pub(super) fn write_view(&mut self, id: Uuid7, form: &Form) -> Result<(), String> {
        let mut view = self
            .views
            .book
            .get(&id)
            .cloned()
            .ok_or_else(|| "the view is gone".to_owned())?;
        view.plane = form.plane;
        form.apply_edits(&mut view)?;
        self.views.book.update(view).map_err(|e| e.to_string())?;
        // The camera follows the new definition; a session camera would hide the change.
        self.views.cameras.remove(&id);
        let Some(view) = self.views.book.get(&id).cloned() else {
            return Err("the view is gone".to_owned());
        };
        let camera = Camera::from_view(&view, self.view_origin(), self.view_extent());
        if let Err(e) = &camera {
            self.view_note(Err(e.to_string()));
        }
        // Every pane on the view takes its new display, camera and name.
        for pane in self.views.panes.iter_mut().filter(|p| p.view == Some(id)) {
            if let Ok(camera) = &camera {
                pane.camera = *camera;
                pane.toggled = None;
            }
            pane.mode = view.render_mode;
            pane.grids = view.grids_visible;
            pane.set_view(Some(&view));
            pane.filtered = None;
        }
        if self.views.active() == Some(id) {
            match Self::input_plane_of(&view) {
                Some(plane) => self.install_plane(plane),
                // A view that no longer installs its plane (made the default) gives the free
                // work plane back, as leaving it for a free view does.
                None => {
                    if let Some(plane) = self.views_input.take() {
                        self.install_plane(plane);
                    }
                }
            }
            self.tool_note = None;
            if self.views.shown != self.views.active_hidden()
                || self.views.shown_representation != self.views.active_representation()
            {
                self.recolour();
            }
        }
        Ok(())
    }

    fn create_views_from_form(&mut self) -> Result<Option<String>, String> {
        let mut form = self.views.form.clone();
        // Without a name a view is temporary. The book still needs a name, so it gets a
        // default one; a batch of grid families is named by its prefixes instead.
        let batch_named =
            form.construction == Construction::GridAxes && form.axis_batch == AxisBatch::Families;
        let unnamed = form.name.trim().is_empty() && !batch_named;
        if unnamed && form.default {
            return Err("The default view needs a name.".into());
        }
        if unnamed {
            if matches!(
                form.construction,
                Construction::Level | Construction::Assembly
            ) {
                return Err("These views are saved with the model: give them a name.".into());
            }
            form.name = self.views.book.next_default_name();
        }
        let origin = self.view_origin();
        let mut camera_rotation = None;
        let single =
            |plane: WorkPlane| -> Vec<(String, WorkPlane, Option<f64>, Option<Projection>)> {
                vec![(form.name.trim().to_owned(), plane, None, None)]
            };
        let planned = match form.construction {
            Construction::PlanXy => single(
                views::coordinate_plane("xy", form.plane_offset()?).map_err(|e| e.to_string())?,
            ),
            Construction::ElevationXz => single(
                views::coordinate_plane("xz", form.plane_offset()?).map_err(|e| e.to_string())?,
            ),
            Construction::ElevationYz => single(
                views::coordinate_plane("yz", form.plane_offset()?).map_err(|e| e.to_string())?,
            ),
            Construction::TwoPoints
            | Construction::ThreePoints
            | Construction::Surface
            | Construction::SurfaceEdge => {
                // A cancelled pick leaves no plane: never a default one.
                if !form.picked {
                    return Err("Pick the points in the model first.".into());
                }
                single(form.plane)
            }
            Construction::WorkPlane => single(self.tools.plane.unwrap_or_default()),
            Construction::CurrentCamera => {
                let camera = self
                    .views
                    .active_pane()
                    .map(|p| p.camera)
                    .ok_or_else(|| "Open a view to take its camera.".to_owned())?;
                let (plane, _) = camera.frame(origin).map_err(|e| e.to_string())?;
                // A 3D camera is kept as a 3D view on the ground plane (see `spatial_frame`).
                match spatial_frame(&plane) {
                    Some((ground, rotation)) => {
                        camera_rotation = Some(rotation);
                        single(ground)
                    }
                    None => single(plane),
                }
            }
            Construction::GridAxes => {
                let grid = self
                    .grid_scene
                    .query_grids
                    .get(form.grid)
                    .ok_or_else(|| "The model has no grid to place views on.".to_owned())?;
                match form.axis_batch {
                    AxisBatch::Single => {
                        single(views::grid_axis(grid, form.axis.trim()).map_err(|e| e.to_string())?)
                    }
                    AxisBatch::Families => {
                        let [u, v] = form.families;
                        views::grid_views(grid, u, v)
                            .map_err(|e| e.to_string())?
                            .into_iter()
                            .map(|axis| {
                                let prefix = form
                                    .prefixes
                                    .get(usize::from(axis.family))
                                    .map_or("", |p| p.trim());
                                let name = if prefix.is_empty() {
                                    axis.label.clone()
                                } else {
                                    format!("{prefix} {}", axis.label)
                                };
                                (name, axis.plane, None, None)
                            })
                            .collect()
                    }
                }
            }
            Construction::Part => {
                let loaded = self
                    .loaded
                    .as_ref()
                    .ok_or_else(|| "No model is loaded.".to_owned())?;
                let id = self
                    .editor
                    .selected()
                    .and_then(|s| beamcraft_engine::ElementId::parse(&s.id).ok())
                    .ok_or_else(|| "Select the part first, then create its views.".to_owned())?;
                let sides = match form.side {
                    SideChoice::Four => PartSide::FOUR.to_vec(),
                    SideChoice::One(side) => vec![side],
                };
                let four = form.side == SideChoice::Four;
                sides
                    .into_iter()
                    .map(|side| {
                        let (plane, span) = views::part_plane(&loaded.snapshot, &id, side)
                            .map_err(|e| e.to_string())?;
                        let name = if four {
                            format!("{} {}", form.name.trim(), side.as_str())
                        } else {
                            form.name.trim().to_owned()
                        };
                        // Every side, the 3D one too, starts orthographic.
                        Ok((name, plane, Some(span), Some(Projection::Orthographic)))
                    })
                    .collect::<Result<Vec<_>, String>>()?
            }
            Construction::Level | Construction::Assembly => {
                self.run_store_view(&form)?;
                return Ok(None);
            }
        };
        let batch = planned.len() > 1
            || matches!(form.construction, Construction::GridAxes)
                && form.axis_batch == AxisBatch::Families
            || form.side == SideChoice::Four && form.construction == Construction::Part;
        if planned.is_empty() {
            return Err("The batch selects no view.".into());
        }
        let mut names: Vec<String> = Vec::new();
        let mut made = Vec::new();
        for (name, plane, span, projection) in planned {
            let name = if batch {
                self.views.book.unique_name(&name, &names)
            } else {
                name
            };
            names.push(name.clone());
            let mut view = ModelView::new(fresh_id()?, &name, plane, 1.0);
            let mut each = form.clone();
            each.name = name;
            // Only the first view of a batch can take the default mark.
            each.default = form.default && made.is_empty();
            each.apply(&mut view)?;
            if let Some(rotation) = camera_rotation {
                view.rotation_rad = rotation;
            }
            view.temporary = unnamed;
            if let Some(span) = span {
                view.span_mm = span;
            }
            if let Some(projection) = projection {
                view.projection = projection;
            }
            made.push(view);
        }
        let first = made.first().map(|v| v.id);
        let count = made.len();
        self.views
            .book
            .insert_all(made)
            .map_err(|e| e.to_string())?;
        if let Some(first) = first {
            self.views.selected.clear();
            self.views.selected.insert(first);
            // A new view opens as a tab of the active group, like from the browser, instead of
            // taking over the active tab (issue 569 item 19).
            self.open_view_at(first, None);
            // The panel moves on to the created view's properties.
            self.edit_view(first);
        }
        Ok(Some(if count == 1 {
            "The view was created; the model is unchanged.".into()
        } else {
            format!("{count} views were created; the model is unchanged.")
        }))
    }

    /// Reads the planes for level or assembly views before saving the view book.
    fn run_store_view(&mut self, form: &Form) -> Result<(), String> {
        use beamcraft_commands::view::construction::{AssemblySides, StoreConstruction};
        use beamcraft_host::control::Cancellation;
        use beamcraft_model::id::ElementId;

        let construction = match form.construction {
            Construction::Level => match form.levels {
                None => StoreConstruction::Level(form.level.trim().to_owned()),
                Some(pick) => StoreConstruction::Levels(pick),
            },
            Construction::Assembly => {
                let selected = self
                    .editor
                    .selected()
                    .ok_or_else(|| "Select a part of the assembly first.".to_owned())?;
                let part = ElementId::parse(&selected.id).map_err(|error| error.to_string())?;
                let sides = match form.side {
                    SideChoice::Four => AssemblySides::Four,
                    SideChoice::One(side) => AssemblySides::One(side),
                };
                StoreConstruction::Assembly { part, sides }
            }
            _ => return Err("Choose a level or assembly construction.".into()),
        };
        let batch = construction.is_batch();
        let name = form.name.trim().to_owned();
        let mut probe = ModelView::new(fresh_id()?, "probe", WorkPlane::default(), 1.0);
        form.apply(&mut probe)?;
        // These stored constructions use the full representation and start without overrides.
        probe.representation = beamcraft_engine::Representation::Full;
        probe.overrides.clear();
        let store = self.source.store.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("beamcraft-views".into())
            .spawn(move || {
                let result = (|| {
                    let worker = crate::command::model_worker().map_err(|error| error.message)?;
                    let control = crate::command::control_for(Cancellation::default())
                        .map_err(|error| error.message)?;
                    let planned = beamcraft_commands::worker::plan_views_at(
                        &worker,
                        store.clone(),
                        name,
                        construction,
                        &control,
                    )
                    .map_err(|error| error.message)?;
                    if planned.is_empty() {
                        return Err("The batch selects no view.".to_owned());
                    }
                    let mut book = crate::views::load(&store)?;
                    let baseline = book.clone();
                    let mut names = Vec::new();
                    let mut created = Vec::new();
                    for plan in planned {
                        let name = if batch {
                            book.unique_name(&plan.name, &names)
                        } else {
                            plan.name
                        };
                        let mut view =
                            ModelView::new(fresh_id()?, &name, plan.plane, probe.span_mm);
                        names.push(name);
                        view.apply_display_properties(&probe);
                        view.folder.clone_from(&probe.folder);
                        view.favorite = probe.favorite;
                        view.is_default = probe.is_default;
                        created.push(view);
                    }
                    book.insert_all(created)
                        .map_err(|error| error.to_string())?;
                    crate::views::persist(&store, &book, &baseline)?;
                    Ok(())
                })();
                let _ = tx.send(result);
            })
            .map_err(|_| "the view command could not be started".to_owned())?;
        self.views.job = Some(rx);
        Ok(())
    }

    /// Applies an answered store-backed construction: the book is read back from the file,
    /// keeping this session's temporary views.
    pub(crate) fn poll_view_job(&mut self) {
        let Some(rx) = &self.views.job else { return };
        let answer = match rx.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("the view command ended without a result".into())
            }
        };
        self.views.job = None;
        match answer.and_then(|()| crate::views::load(&self.source.store)) {
            Ok(mut book) => {
                let temporary: Vec<ModelView> = self
                    .views
                    .book
                    .views()
                    .iter()
                    .filter(|v| v.temporary)
                    .cloned()
                    .collect();
                for view in temporary {
                    let _ = book.insert(view);
                }
                let before: Vec<Uuid7> = self.views.book.views().iter().map(|v| v.id).collect();
                let added: Vec<Uuid7> = book
                    .views()
                    .iter()
                    .map(|v| v.id)
                    .filter(|id| !before.contains(id))
                    .collect();
                self.views.baseline = book.clone();
                self.views.book = book;
                self.view_note(Ok(format!(
                    "{} view(s) were created; the model is unchanged.",
                    added.len()
                )));
                if let Some(first) = added.first().copied() {
                    self.open_view_at(first, None);
                    self.edit_view(first);
                }
            }
            Err(e) => self.view_note(Err(e)),
        }
    }

    /// Esc, Backspace, Ctrl+P and Ctrl+Tab for views.
    pub(crate) fn view_shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let (toggle, cycle, escape, back) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::P),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab),
                self.views.picking.is_some()
                    && i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                !typing
                    && self.views.picking.is_some()
                    && i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace),
            )
        });
        if escape {
            self.views.picking = None;
            self.view_note(Ok("The view pick was cancelled.".into()));
        }
        if back && let Some(picking) = &mut self.views.picking {
            picking.undo();
        }
        if toggle {
            self.toggle_view_plane();
        }
        if cycle && let Some(next) = self.views.next_open() {
            self.activate_view(Some(next));
        }
    }

    /// Draws the picked points, the line to the cursor and the prompt while a view pick runs.
    pub(crate) fn paint_view_picking(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        view: &crate::camera::View,
        hover: Option<crate::edit::Ray>,
    ) {
        let Some(picking) = &self.views.picking else {
            return;
        };
        let origin = self.view_origin();
        let palette = crate::theme::Palette::current(ui);
        let painter = ui.painter_at(rect);
        let [ox, oy, oz] = origin;
        let screen = |[px, py, pz]: [f64; 3]| -> Option<egui::Pos2> {
            let local = [(px - ox) as f32, (py - oy) as f32, (pz - oz) as f32];
            let [x, y, z] = view.project(local);
            (z.is_finite() && (0.0..=1.0).contains(&z)).then(|| {
                egui::pos2(
                    rect.center().x + x * rect.width() / 2.0,
                    rect.center().y - y * rect.height() / 2.0,
                )
            })
        };
        let cursor = hover.and_then(|ray| {
            if picking.face.is_none()
                && matches!(
                    picking.construction,
                    Construction::Surface | Construction::SurfaceEdge
                )
            {
                None
            } else {
                self.view_point(ray)
            }
        });
        let mut last = None;
        for (index, point) in picking.points.iter().enumerate() {
            if let Some(at) = screen(*point) {
                if let Some(prev) = last {
                    painter.line_segment([prev, at], egui::Stroke::new(1.5, palette.select));
                }
                painter.circle_filled(at, 5.0, palette.select);
                painter.text(
                    at + egui::vec2(7.0, -7.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{}", index + 1),
                    egui::FontId::proportional(12.0),
                    palette.text,
                );
                last = Some(at);
            }
        }
        if let (Some(prev), Some(cursor)) = (last, cursor.and_then(screen)) {
            painter.line_segment([prev, cursor], egui::Stroke::new(1.0, palette.select));
        }
        if let Some(at) = cursor.and_then(screen) {
            painter.circle_stroke(at, 6.0, egui::Stroke::new(1.5, palette.select));
        }
        let prompt = format!(
            "{} · {}   Esc: cancel · Backspace: undo point",
            picking.construction.label(),
            picking.construction.prompt(picking.done())
        );
        painter.text(
            rect.left_top() + egui::vec2(12.0, 12.0),
            egui::Align2::LEFT_TOP,
            prompt,
            egui::FontId::proportional(13.0),
            palette.text,
        );
    }

    /// The browser: icon tabs, a search field and icon toggles on top, and below them the
    /// views grouped by folder, with quick access, favourites, multi-select, a context menu,
    /// cut/copy/paste and drag to a folder.
    pub(crate) fn view_browser(&mut self, ui: &mut egui::Ui) {
        use crate::views::BrowserTab;
        let palette = theme::Palette::current(ui);
        // Every tab keeps the panel as wide as the Views tab has made it.
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (tab, icon, label) in [
                (BrowserTab::Views, theme::Icon::ViewFrame, "Views"),
                (BrowserTab::Drawings, theme::Icon::Sheet, "Drawings"),
                (BrowserTab::Schedules, theme::Icon::Table, "Schedules"),
            ] {
                if browser_tab(ui, icon, label, self.views.tab == tab).clicked() {
                    self.views.tab = tab;
                }
            }
        });
        ui.add_space(4.0);
        if self.views.tab != BrowserTab::Views {
            ui.label(
                egui::RichText::new("Not listed in this browser yet.")
                    .size(11.0)
                    .color(palette.muted),
            );
            return;
        }
        // One row: the search field, then the new-folder button and the filter menu. A filter
        // that is on lights the funnel, so a short list never looks like a missing view.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            crate::kit::search_field(ui, &mut self.views.search, "Search views", 56.0);
            if theme::icon_toggle(
                ui,
                theme::Icon::NewFolder,
                "New folder (inside the selected view's folder)",
                self.views.new_folder,
            )
            .clicked()
            {
                let parent = self
                    .views
                    .selected
                    .iter()
                    .next()
                    .and_then(|id| self.views.book.get(id))
                    .map_or_else(String::new, |view| view.folder.clone());
                self.views.new_folder = !self.views.new_folder;
                self.views.folder_parent = parent;
                self.views.destination.clear();
            }
            let filtering = self.views.quick_access || self.views.favorites_only;
            let funnel = theme::icon_toggle(
                ui,
                theme::Icon::Filter,
                "Show: quick access, favourites, previews",
                filtering || self.views.previews_on,
            );
            egui::Popup::menu(&funnel)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_min_width(220.0);
                    ui.checkbox(
                        &mut self.views.quick_access,
                        "Quick access (favourites, temporary, open)",
                    );
                    ui.checkbox(&mut self.views.favorites_only, "Favourites only");
                    ui.separator();
                    ui.checkbox(&mut self.views.previews_on, "Show previews");
                });
        });
        if self.views.selected.len() > 1 {
            ui.horizontal(|ui| {
                let label = format!("Open {} selected views", self.views.selected.len());
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(label).size(11.0).color(palette.link),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    for id in self.views.selected.clone() {
                        self.open_view_at(id, None);
                    }
                }
            });
        }
        if self.views.new_folder {
            let parent = self.views.folder_parent.clone();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                theme::icon(ui, theme::Icon::Folder, 16.0, palette.muted);
                let place = if parent.is_empty() {
                    "the top level".to_owned()
                } else {
                    parent.clone()
                };
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.views.destination)
                        .hint_text(format!("New folder in {place}"))
                        .char_limit(crate::views::FIELD)
                        .desired_width((ui.available_width() - 60.0 - FIT).max(40.0)),
                );
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if theme::icon_toggle(ui, theme::Icon::Check, "Create the folder", false).clicked()
                    || enter
                {
                    let name = self.views.destination.trim().to_owned();
                    let folder = crate::views::new_folder_path(&parent, &name);
                    match self.views.book.create_folder(&folder) {
                        Ok(()) => {
                            self.views.new_folder = false;
                            self.persist_views();
                        }
                        Err(e) => self.view_note(Err(e.to_string())),
                    }
                }
                if theme::icon_toggle(ui, theme::Icon::Close, "Cancel", false).clicked() {
                    self.views.new_folder = false;
                }
            });
        }
        ui.add_space(2.0);
        ui.separator();
        let tree = self.views.browser_tree();
        let home = self.views.browser_home();
        let order: Vec<Uuid7> = home.into_iter().chain(tree.all_views()).collect();
        let mut actions: Vec<BrowserAction> = Vec::new();
        let mut budget = true;
        let confirm = self.views.confirm_delete;
        let footer = if confirm.is_some() { 72.0 } else { 0.0 };
        let presets: Vec<String> = self.preset_choices().into_iter().map(|p| p.name).collect();
        egui::ScrollArea::vertical()
            .id_salt("view-browser")
            .max_height((ui.available_height() - footer).max(60.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.views.book.views().is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "No views yet. Create one with the View commands in the ribbon.",
                        )
                        .size(11.0)
                        .color(palette.muted),
                    );
                }
                let ctx = BrowserContext {
                    order: &order,
                    presets: &presets,
                };
                let mut listed = false;
                if let Some(view) = home.and_then(|id| self.views.book.get(&id).cloned()) {
                    listed = true;
                    ui.horizontal(|ui| {
                        ui.add_space(crate::kit::CHEVRON - ui.spacing().item_spacing.x);
                        ui.vertical(|ui| {
                            self.browser_view_row(ui, &view, &ctx, &mut actions, &mut budget);
                        });
                    });
                }
                // The top level: the folders, then the views no folder holds, lined up with the
                // folders' names so a view's icon sits under a folder's icon.
                for folder in &tree.folders {
                    listed = true;
                    self.browser_folder(ui, folder, &ctx, &mut actions, &mut budget);
                }
                for view_id in &tree.views {
                    if let Some(view) = self.views.book.get(view_id).cloned() {
                        listed = true;
                        ui.horizontal(|ui| {
                            ui.add_space(crate::kit::CHEVRON - ui.spacing().item_spacing.x);
                            ui.vertical(|ui| {
                                self.browser_view_row(ui, &view, &ctx, &mut actions, &mut budget);
                            });
                        });
                    }
                }
                // The free space under the list takes a dropped view out of its folder.
                let rest = ui.allocate_response(
                    egui::vec2(ui.available_width(), ui.available_height().max(24.0)),
                    egui::Sense::hover(),
                );
                if let Some(view) = rest.dnd_release_payload::<Uuid7>() {
                    actions.push(BrowserAction::Move(*view, String::new()));
                }
                rest.context_menu(|ui| {
                    if ui.button("New folder…").clicked() {
                        actions.push(BrowserAction::NewFolder(String::new()));
                        ui.close();
                    }
                });
                if !listed && !self.views.book.views().is_empty() {
                    ui.label(
                        egui::RichText::new("No views match.")
                            .size(11.0)
                            .color(palette.muted),
                    );
                }
            });
        if let Some(id) = confirm {
            let name = self
                .views
                .book
                .get(&id)
                .map_or_else(String::new, |v| v.name.clone());
            ui.separator();
            ui.label(format!("Delete view “{name}”? The model is unchanged."));
            ui.horizontal(|ui| {
                if ui.button("Delete").clicked() {
                    actions.push(BrowserAction::ConfirmDelete(id));
                }
                if ui.button("Keep").clicked() {
                    self.views.confirm_delete = None;
                }
            });
        }
        for action in actions {
            self.browser_action(action);
        }
        if let Some(Err(note)) = &self.views.note {
            let note = note.clone();
            ui.colored_label(palette.error, note);
        }
    }
    /// One folder of the browser tree, collapsible, with its subfolders and its views. A view dropped on the node's header moves into it;
    /// its menu makes a folder inside it, opens or closes everything in it, and deletes it when
    /// it is an empty folder.
    #[allow(clippy::too_many_arguments)]
    fn browser_folder(
        &mut self,
        ui: &mut egui::Ui,
        node: &crate::views::FolderNode,
        ctx: &BrowserContext<'_>,
        actions: &mut Vec<BrowserAction>,
        budget: &mut bool,
    ) {
        let palette = theme::Palette::current(ui);
        let salt = format!("view-folder-{}", node.stored);
        let id = ui.make_persistent_id(salt);
        let all = node.all_views();
        let mut toggle = false;
        let dragging = egui::DragAndDrop::has_payload_of_type::<Uuid7>(ui.ctx());
        let (node_ui, header_row, ()) = crate::kit::TreeNode::header(ui, id, true, |ui| {
            theme::icon(ui, theme::Icon::Folder, 16.0, palette.muted);
            let renaming = self
                .views
                .folder_rename
                .as_ref()
                .is_some_and(|(stored, _)| *stored == node.stored);
            if renaming {
                // Renamed in place, as a file browser does: Enter keeps the name, Esc drops it.
                if let Some((_, typed)) = self.views.folder_rename.as_mut() {
                    let field = ui.add(
                        egui::TextEdit::singleline(typed)
                            .desired_width((ui.available_width() - crate::kit::FIT).max(60.0))
                            .char_limit(crate::views::FIELD),
                    );
                    if !field.has_focus() && !field.lost_focus() {
                        field.request_focus();
                    }
                    let (enter, escape) = ui.input(|i| {
                        (
                            i.key_pressed(egui::Key::Enter),
                            i.key_pressed(egui::Key::Escape),
                        )
                    });
                    if escape {
                        actions.push(BrowserAction::CancelRename);
                    } else if field.lost_focus() || enter {
                        actions.push(BrowserAction::RenameFolder(
                            node.stored.clone(),
                            typed.trim().to_owned(),
                        ));
                    }
                }
                return;
            }
            let name = ui.add(
                egui::Label::new(
                    egui::RichText::new(node.name.as_str())
                        .size(12.0)
                        .strong()
                        .color(palette.text),
                )
                .truncate()
                .sense(egui::Sense::click()),
            );
            count_pill(ui, all.len());
            toggle = name.clicked();
            // Rename and delete show on the row under the pointer, as small icons at its end.
            // The whole row band counts, the icons' own place too: the row's laid-out rect ends
            // after the count while the icons are hidden, so testing it hid the icons again as
            // soon as the pointer moved onto them, and a hovered name took the hover from it.
            let band = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), name.rect.y_range())
                .expand2(egui::vec2(0.0, 3.0));
            let over = ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|pos| band.contains(pos))
                && ui
                    .ctx()
                    .layer_id_at(ui.input(|i| i.pointer.hover_pos()).unwrap_or_default())
                    == Some(ui.layer_id());
            if over {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if small_icon(
                        ui,
                        theme::Icon::Delete,
                        "Delete the folder (its views move up)",
                    )
                    .clicked()
                    {
                        actions.push(BrowserAction::DeleteFolder(node.stored.clone()));
                    }
                    if small_icon(ui, theme::Icon::Rename, "Rename the folder").clicked() {
                        actions.push(BrowserAction::StartRename(node.stored.clone()));
                    }
                });
            }
            name.context_menu(|ui| {
                if ui.button("New folder…").clicked() {
                    actions.push(BrowserAction::NewFolder(node.stored.clone()));
                    ui.close();
                }
                if !all.is_empty() {
                    if ui.button("Open all").clicked() {
                        actions.push(BrowserAction::OpenAll(all.clone()));
                        ui.close();
                    }
                    if ui.button("Close all").clicked() {
                        actions.push(BrowserAction::CloseAll(all.clone()));
                        ui.close();
                    }
                }
                if ui.button("Rename folder").clicked() {
                    actions.push(BrowserAction::StartRename(node.stored.clone()));
                    ui.close();
                }
                if ui.button("Delete folder").clicked() {
                    actions.push(BrowserAction::DeleteFolder(node.stored.clone()));
                    ui.close();
                }
            });
        });
        node_ui.body(ui, |ui| {
            for folder in &node.folders {
                self.browser_folder(ui, folder, ctx, actions, budget);
            }
            if all.is_empty() {
                ui.label(
                    egui::RichText::new("Empty folder")
                        .size(11.0)
                        .color(palette.muted),
                );
            }
            for view_id in &node.views {
                if let Some(view) = self.views.book.get(view_id).cloned() {
                    self.browser_view_row(ui, &view, ctx, actions, budget);
                }
            }
        });
        let header = header_row;
        if dragging && header.contains_pointer() {
            ui.painter().rect_stroke(
                header.rect,
                3,
                egui::Stroke::new(1.5, palette.link),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(view) = header.dnd_release_payload::<Uuid7>() {
            actions.push(BrowserAction::Move(*view, node.stored.clone()));
        }
        if toggle {
            crate::kit::toggle_node(ui, id, true);
        }
    }

    /// One view row of the browser: a click selects it and shows its properties, a double
    /// click opens it as a tab, a drag moves it to a folder or opens it in the work area where
    /// it is dropped, and its menu holds the view's actions.
    fn browser_view_row(
        &mut self,
        ui: &mut egui::Ui,
        view: &ModelView,
        ctx: &BrowserContext<'_>,
        actions: &mut Vec<BrowserAction>,
        budget: &mut bool,
    ) {
        if self.views.previews_on {
            match self.view_preview(view, budget) {
                Some(texture) => {
                    ui.image((texture, egui::vec2(160.0, 100.0)));
                }
                None => {
                    ui.small("Preparing the preview…");
                }
            }
        }
        let response = browser_row(
            ui,
            BrowserRow {
                // The default view is the model's home view: the house is its icon.
                icon: Some(if view.is_default {
                    theme::Icon::Home
                } else {
                    crate::views::view_kind(view).icon()
                }),
                name: &view.name,
                selected: self.views.selected.contains(&view.id)
                    || self.views.active() == Some(view.id),
                open: self.views.open.contains(&view.id),
                favorite: view.favorite,
                temporary: view.temporary,
                default: view.is_default,
            },
        );
        response.dnd_set_drag_payload(view.id);
        if response.double_clicked() {
            actions.push(BrowserAction::Activate(view.id));
        } else if response.clicked() {
            let m = ui.input(|i| i.modifiers);
            actions.push(BrowserAction::Click(
                view.id,
                m.command,
                m.shift,
                ctx.order.to_vec(),
            ));
        }
        response.context_menu(|ui| {
            let mut item = |ui: &mut egui::Ui, label: &str, action: BrowserAction| {
                if ui.button(label).clicked() {
                    actions.push(action);
                    ui.close();
                }
            };
            item(ui, "Open", BrowserAction::Activate(view.id));
            item(ui, "Open beside", BrowserAction::Window(view.id));
            item(ui, "Properties", BrowserAction::Properties(view.id));
            ui.separator();
            item(ui, "Duplicate", BrowserAction::Duplicate(view.id));
            if !ctx.presets.is_empty() {
                ui.menu_button("Apply view preset", |ui| {
                    for name in ctx.presets {
                        item(ui, name, BrowserAction::ApplyPreset(view.id, name.clone()));
                    }
                });
            }
            item(
                ui,
                "Save as view preset",
                BrowserAction::SavePreset(view.id),
            );
            item(
                ui,
                if view.favorite {
                    "Remove from favourites"
                } else {
                    "Add to favourites"
                },
                BrowserAction::Favorite(view.id),
            );
            if !view.is_default && !view.temporary {
                item(ui, "Make default", BrowserAction::SetDefault(view.id));
            }
            ui.separator();
            item(ui, "Close", BrowserAction::Close(view.id));
            if !view.is_default {
                item(ui, "Delete…", BrowserAction::Delete(view.id));
            }
        });
    }

    pub(crate) fn browser_action(&mut self, action: BrowserAction) {
        match action {
            // As in Revit's browser: a click selects the view and shows its properties, a double
            // click opens it.
            BrowserAction::Click(id, ctrl, shift, order) => {
                self.views.use_shown.clear();
                if self.views.click(id, ctrl, shift, &order) {
                    self.edit_view(id);
                } else if !self
                    .views
                    .form
                    .id
                    .is_some_and(|shown| self.views.selected.contains(&shown))
                {
                    let target = self
                        .views
                        .selected
                        .get(&id)
                        .or_else(|| self.views.selected.first())
                        .copied();
                    if let Some(target) = target {
                        self.edit_view(target);
                    } else if self.bench == Bench::View {
                        self.set_bench(Bench::Select);
                    }
                }
            }
            BrowserAction::Activate(id) => self.open_view_at(id, None),
            BrowserAction::NewFolder(parent) => {
                self.views.new_folder = true;
                self.views.folder_parent = parent;
                self.views.destination.clear();
            }
            BrowserAction::ApplyPreset(id, name) => {
                match self.preset_choices().into_iter().find(|p| p.name == name) {
                    Some(preset) => self.apply_preset_to(id, &preset),
                    None => self.view_note(Err(format!("No view preset is named “{name}”."))),
                }
            }
            BrowserAction::SavePreset(id) => {
                if let Some(view) = self.views.book.get(&id) {
                    let name = view.name.clone();
                    self.save_preset_from(id, &name);
                }
            }
            BrowserAction::Window(id) => self.open_beside(Some(id)),
            BrowserAction::Properties(id) => self.edit_view(id),
            BrowserAction::Favorite(id) => {
                if let Some(mut view) = self.views.book.get(&id).cloned() {
                    view.favorite = !view.favorite;
                    self.keep_view(view);
                }
            }
            BrowserAction::Duplicate(id) => {
                if let Some(view) = self.views.book.get(&id).cloned() {
                    let name = self
                        .views
                        .book
                        .unique_name(&format!("{} copy", view.name), &[]);
                    self.copy_view(&view, name, view.folder.clone());
                }
            }
            // Closing a view closes its panes; the work area may end up empty.
            BrowserAction::Close(id) => self.close_view(id),
            BrowserAction::Delete(id) => {
                if self.views.book.get(&id).is_some_and(|v| v.is_default) {
                    self.view_note(Err(
                        "The default view cannot be deleted: make another view the default first."
                            .into(),
                    ));
                } else {
                    self.views.confirm_delete = Some(id);
                }
            }
            BrowserAction::ConfirmDelete(id) => {
                self.views.confirm_delete = None;
                if self.views.book.get(&id).is_some_and(|v| v.is_default) {
                    return;
                }
                self.close_view(id);
                self.views.forget(&id);
                match self.views.book.remove(&id) {
                    Ok(_) => {
                        // The preview's egui texture is freed only by `release`, not on drop;
                        // the kept target leaves no other trace (upstream issue 855).
                        if let Some((_, mut gone)) = self.views.previews.remove(&id) {
                            gone.release(&self.state);
                        }
                    }
                    Err(e) => self.view_note(Err(e.to_string())),
                }
                self.persist_views();
            }
            BrowserAction::SetDefault(id) => match self.views.book.set_default(&id) {
                Ok(()) => {
                    self.persist_views();
                }
                Err(e) => self.view_note(Err(e.to_string())),
            },
            // A folder is removed with its contents kept: they move up one level.
            BrowserAction::DeleteFolder(folder) => match self.views.book.dissolve_folder(&folder) {
                Ok(moved) => {
                    self.persist_views();
                    self.view_note(Ok(match moved {
                        0 => "Folder deleted.".to_owned(),
                        n => format!("Folder deleted; its {n} views moved up."),
                    }));
                }
                Err(e) => self.view_note(Err(e.to_string())),
            },
            BrowserAction::StartRename(folder) => {
                let name = folder.rsplit('/').next().unwrap_or(&folder).to_owned();
                self.views.folder_rename = Some((folder, name));
            }
            BrowserAction::CancelRename => self.views.folder_rename = None,
            BrowserAction::RenameFolder(folder, name) => {
                self.views.folder_rename = None;
                let parent = folder.rsplit_once('/').map_or("", |(p, _)| p);
                let target = crate::views::new_folder_path(parent, &name);
                if target != folder && !name.is_empty() {
                    match self.views.book.rename_folder(&folder, &target) {
                        Ok(_) => {
                            self.persist_views();
                        }
                        Err(e) => self.view_note(Err(e.to_string())),
                    }
                }
            }
            BrowserAction::OpenAll(ids) => {
                for id in ids {
                    self.open_pane(Some(id));
                }
            }
            BrowserAction::CloseAll(ids) => {
                for id in ids {
                    self.close_view(id);
                }
            }
            BrowserAction::Move(id, folder) => {
                if let Some(mut view) = self.views.book.get(&id).cloned() {
                    view.folder = folder;
                    self.keep_view(view);
                }
            }
        }
    }

    /// The view presets a view can be filled from, as the part presets fill a new part: the
    /// user's own first, then the environment's that the user does not shadow by name.
    pub(crate) fn preset_choices(&self) -> Vec<beamcraft_engine::presets::ViewPreset> {
        let mut out: Vec<_> = self.views.presets.presets().to_vec();
        for preset in &self.tools.definitions.view_presets {
            if !out
                .iter()
                .any(|p| p.name.to_lowercase() == preset.name.to_lowercase())
            {
                out.push(preset.clone());
            }
        }
        out
    }

    /// The filters a view can use: the model's own first, then the environment's that the
    /// model does not shadow by name.
    pub(crate) fn filter_choices(&self) -> Vec<beamcraft_engine::views::ViewFilter> {
        let mut out: Vec<_> = self.views.book.filters().to_vec();
        for filter in &self.tools.definitions.view_filters {
            if self.views.book.filter(&filter.name).is_none() {
                out.push(filter.clone());
            }
        }
        out
    }

    /// Makes sure the model has the filter `name`: an environment filter of that name is
    /// copied into the model's views the first time a view uses it.
    pub(crate) fn adopt_filter(&mut self, name: &str) -> Result<(), String> {
        if self.views.book.filter(name).is_some() {
            return Ok(());
        }
        let filter = self
            .tools
            .definitions
            .view_filters
            .iter()
            .find(|f| f.name.to_lowercase() == name.to_lowercase())
            .cloned()
            .ok_or_else(|| format!("No filter is named “{name}”."))?;
        self.views
            .book
            .save_filter(filter, None)
            .map_err(|e| e.to_string())
    }

    /// Fills view `id`'s display from `preset` (its filters come along) and saves it.
    pub(crate) fn apply_preset_to(
        &mut self,
        id: Uuid7,
        preset: &beamcraft_engine::presets::ViewPreset,
    ) {
        for o in &preset.overrides {
            if let Err(e) = self.adopt_filter(&o.filter) {
                return self.view_note(Err(e));
            }
        }
        let Some(mut view) = self.views.book.get(&id).cloned() else {
            return;
        };
        if let Err(e) = preset.apply_to(&mut view) {
            return self.view_note(Err(e.to_string()));
        }
        let name = preset.name.clone();
        self.keep_view(view);
        self.view_note(Ok(format!("The view now shows as “{name}”.")));
        if self.views.subject == Subject::SavedView(id) {
            self.edit_view(id);
        }
        self.refresh_filter_overlays();
    }

    /// Writes the user's view presets into the configuration directory.
    fn persist_presets(&mut self) -> Result<(), String> {
        crate::views::persist_presets(self.source.config_dir.as_deref(), &self.views.presets)
    }

    /// Saves view `id`'s display as the user's view preset `name` (replacing one of that
    /// name).
    pub(crate) fn save_preset_from(&mut self, id: Uuid7, name: &str) {
        let Some(view) = self.views.book.get(&id) else {
            return;
        };
        let preset = beamcraft_engine::presets::ViewPreset::from_view(name, view);
        match self
            .views
            .presets
            .save(preset)
            .map_err(|e| e.to_string())
            .and_then(|()| self.persist_presets())
        {
            Ok(()) => {
                self.view_note(Ok(format!("Saved the view preset “{}”.", name.trim())));
            }
            Err(e) => self.view_note(Err(e.to_string())),
        }
    }

    /// Saves the display the form shows now as the user's view preset `name`; the filters it
    /// names come into the model with it.
    pub(crate) fn save_preset_from_form(&mut self, name: &str) {
        for o in self.views.form.overrides.clone() {
            if let Err(e) = self.adopt_filter(&o.filter) {
                return self.view_note(Err(e));
            }
        }
        let base = self
            .views
            .form
            .id
            .and_then(|id| self.views.book.get(&id).cloned());
        let mut view = match base {
            Some(view) => view,
            None => match fresh_id() {
                Ok(id) => ModelView::new(id, "preset", self.views.form.plane, 10_000.0),
                Err(e) => return self.view_note(Err(e)),
            },
        };
        let mut form = self.views.form.clone();
        if form.name.trim().is_empty() {
            "preset".clone_into(&mut form.name);
        }
        if let Err(e) = form.apply(&mut view) {
            return self.view_note(Err(e));
        }
        let preset = beamcraft_engine::presets::ViewPreset::from_view(name, &view);
        match self
            .views
            .presets
            .save(preset)
            .map_err(|e| e.to_string())
            .and_then(|()| self.persist_presets())
        {
            Ok(()) => {
                self.views.preset_name = None;
                self.view_note(Ok(format!("Saved the view preset “{}”.", name.trim())));
            }
            Err(e) => self.view_note(Err(e.to_string())),
        }
    }

    /// Deletes the user's view preset `name` and saves the rest. The environment's presets are
    /// not the user's to delete.
    pub(crate) fn delete_user_preset(&mut self, name: &str) {
        match self
            .views
            .presets
            .remove(name)
            .map_err(|e| e.to_string())
            .and_then(|_| self.persist_presets())
        {
            Ok(()) => self.view_note(Ok(format!("Deleted the view preset “{name}”."))),
            Err(e) => self.view_note(Err(e)),
        }
    }

    /// Renames the user's view preset `old` to `new` and saves the book.
    pub(crate) fn rename_user_preset(&mut self, old: &str, new: &str) {
        let renamed = crate::views::rename_preset(&mut self.views.presets, old, new)
            .and_then(|()| self.persist_presets());
        match renamed {
            Ok(()) => {
                self.views.preset_name = None;
                self.view_note(Ok(format!(
                    "Renamed the view preset “{old}” to “{}”.",
                    new.trim()
                )));
            }
            Err(e) => self.view_note(Err(e)),
        }
    }

    /// Writes the user's view presets into a new file in the chosen folder.
    pub(super) fn export_user_presets_to(&mut self, dir: &std::path::Path) {
        match crate::views::export_presets(dir, &self.views.presets, "view-presets") {
            Ok(path) => self.view_note(Ok(format!(
                "Exported {} view preset(s) to {}.",
                self.views.presets.len(),
                path.display()
            ))),
            Err(e) => self.view_note(Err(e.to_string())),
        }
    }

    /// Adds the view presets of the chosen file to the user's, replacing ones of the same
    /// name, and saves the book.
    pub(super) fn import_user_presets_from(&mut self, path: &std::path::Path) {
        let before = self.views.presets.clone();
        let result = crate::views::import_presets(path, &mut self.views.presets)
            .and_then(|count| self.persist_presets().map(|()| count));
        match result {
            Ok(count) => self.view_note(Ok(format!("Imported {count} view preset(s)."))),
            Err(e) => {
                // A refused import leaves the book as it was, in memory and on disk.
                self.views.presets = before;
                self.view_note(Err(e));
            }
        }
    }

    /// Opens the filter editor in the panel on the filter named `target` (the model's or the
    /// environment's), or on a new filter.
    pub(crate) fn open_filter_editor(&mut self, target: Option<String>) {
        if self.bench != Bench::View {
            self.set_bench(Bench::View);
            if self.bench != Bench::View {
                return;
            }
        }
        let existing = target.as_deref().and_then(|name| {
            self.filter_choices()
                .into_iter()
                .find(|f| f.name.to_lowercase() == name.to_lowercase())
        });
        let previous = existing
            .as_ref()
            .filter(|f| self.views.book.filter(&f.name).is_some())
            .map(|f| f.name.clone());
        let filter = existing.unwrap_or_else(|| {
            let name = (1..=beamcraft_engine::view_filter::MAX_FILTERS + 1)
                .map(|n| format!("Filter {n}"))
                .find(|n| self.views.book.filter(n).is_none())
                .unwrap_or_else(|| "New filter".into());
            beamcraft_engine::views::ViewFilter::new(
                &name,
                vec![beamcraft_engine::views::FilterCondition::new(
                    beamcraft_engine::views::FilterField::Type,
                    beamcraft_engine::filter::Operator::Eq,
                    "beam",
                )],
            )
        });
        self.views.filter_edit = Some((filter, previous));
        self.views.note = None;
    }

    /// The filter editor, in the panel in place of the view properties: the filter's name,
    /// whether all or any of its conditions must hold, and one row per condition (field,
    /// operator, value), as Tekla's selection filter rows read; Save keeps it in the model's
    /// views, and a new filter opened from a view's table joins that view.
    pub(crate) fn filter_editor(&mut self, ui: &mut egui::Ui) {
        use beamcraft_engine::views::{FilterCondition, FilterField, FilterMatch};
        let Some((mut filter, previous)) = self.views.filter_edit.clone() else {
            return;
        };
        let palette = theme::Palette::current(ui);
        let choices: Vec<String> = self.filter_choices().into_iter().map(|f| f.name).collect();
        let mut switch_to: Option<Option<String>> = None;
        let mut save = false;
        let mut delete = false;
        let mut back = false;
        egui::ScrollArea::vertical()
            .id_salt("filter-editor")
            .max_height((ui.available_height() - 90.0).max(0.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                type_box(
                    ui,
                    &TypeBox {
                        icon: theme::Icon::Select,
                        kind: if previous.is_some() {
                            "Filter".into()
                        } else {
                            "New filter".into()
                        },
                    },
                );
                ui.add_space(4.0);
                row(ui, "Edit filter", |ui| {
                    egui::ComboBox::from_id_salt("filter-pick")
                        .selected_text(filter.name.clone())
                        .width((ui.available_width() - FIT).max(40.0))
                        .show_ui(ui, |ui| {
                            for name in &choices {
                                if ui.button(name).clicked() {
                                    switch_to = Some(Some(name.clone()));
                                }
                            }
                            ui.separator();
                            if ui.button("New filter").clicked() {
                                switch_to = Some(None);
                            }
                        });
                });
                text(ui, "Name", &mut filter.name);
                if let Some(name) = &previous {
                    let name = name.to_lowercase();
                    let views = self
                        .views
                        .book
                        .views()
                        .iter()
                        .filter(|view| {
                            view.overrides
                                .iter()
                                .any(|item| item.filter.to_lowercase() == name)
                        })
                        .map(|view| view.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    crate::kit::prop_info(
                        ui,
                        "Used in views",
                        Some(if views.is_empty() { "None" } else { &views }),
                        "—",
                    );
                }
                row(ui, "Elements", |ui| {
                    // Wrapped: two toggles exceed the value cell on a narrow panel, and an
                    // unwrapped row would break the second label into letters.
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut filter.matching, FilterMatch::All, "match all");
                        ui.selectable_value(&mut filter.matching, FilterMatch::Any, "match any");
                    });
                });
                section(ui, "Conditions", true, |ui| {
                    let mut remove = None;
                    for (at, condition) in filter.conditions.iter_mut().enumerate() {
                        ui.push_id(("filter-row", at), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let current = match &condition.field {
                                    FilterField::Type => "type",
                                    FilterField::Name => "name",
                                    FilterField::Class => "class",
                                    FilterField::Attribute(_) => "attribute",
                                };
                                let label = FIELDS
                                    .iter()
                                    .find(|(t, _)| *t == current)
                                    .map_or("Field", |(_, l)| l);
                                egui::ComboBox::from_id_salt("field")
                                    .selected_text(label)
                                    .width(76.0)
                                    .show_ui(ui, |ui| {
                                        for (token, label) in FIELDS {
                                            if ui
                                                .selectable_label(token == current, label)
                                                .clicked()
                                                && token != current
                                            {
                                                condition.field = match token {
                                                    "type" => FilterField::Type,
                                                    "name" => FilterField::Name,
                                                    "class" => FilterField::Class,
                                                    _ => FilterField::Attribute(String::new()),
                                                };
                                                condition.op =
                                                    beamcraft_engine::filter::Operator::Eq;
                                                condition.value = match token {
                                                    "type" => "beam".into(),
                                                    "class" => "2".into(),
                                                    _ => String::new(),
                                                };
                                            }
                                        }
                                    });
                                let ops = operators(&condition.field);
                                let op_label = ops
                                    .iter()
                                    .find(|(op, _)| *op == condition.op)
                                    .map_or("?", |(_, l)| l);
                                egui::ComboBox::from_id_salt("op")
                                    .selected_text(op_label)
                                    .width(96.0)
                                    .show_ui(ui, |ui| {
                                        for (op, label) in ops {
                                            ui.selectable_value(&mut condition.op, op, label);
                                        }
                                    });
                                if theme::icon_toggle(
                                    ui,
                                    theme::Icon::Close,
                                    "Remove the condition",
                                    false,
                                )
                                .clicked()
                                {
                                    remove = Some(at);
                                }
                            });
                            ui.horizontal(|ui| {
                                if let FilterField::Attribute(name) = &mut condition.field {
                                    ui.add(
                                        egui::TextEdit::singleline(name)
                                            .hint_text("attribute")
                                            .desired_width(90.0)
                                            .char_limit(128),
                                    );
                                }
                                let typed = matches!(condition.field, FilterField::Type)
                                    && matches!(
                                        condition.op,
                                        beamcraft_engine::filter::Operator::Eq
                                            | beamcraft_engine::filter::Operator::Ne
                                    );
                                if typed {
                                    egui::ComboBox::from_id_salt("value")
                                        .selected_text(condition.value.clone())
                                        .width((ui.available_width() - FIT).max(60.0))
                                        .show_ui(ui, |ui| {
                                            for kind in beamcraft_engine::ElementKind::ALL {
                                                ui.selectable_value(
                                                    &mut condition.value,
                                                    kind.as_token().to_owned(),
                                                    kind.as_token(),
                                                );
                                            }
                                        });
                                } else {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut condition.value)
                                            .hint_text("value, e.g. 250 mm")
                                            .desired_width((ui.available_width() - FIT).max(60.0))
                                            .char_limit(128),
                                    );
                                }
                            });
                            ui.separator();
                        });
                    }
                    if let Some(at) = remove
                        && at < filter.conditions.len()
                    {
                        filter.conditions.remove(at);
                    }
                    if filter.conditions.len() < beamcraft_engine::view_filter::MAX_CONDITIONS
                        && ui.button("Add condition").clicked()
                    {
                        filter.conditions.push(FilterCondition::new(
                            FilterField::Name,
                            beamcraft_engine::filter::Operator::Contains,
                            "",
                        ));
                    }
                    ui.label(
                        egui::RichText::new(match filter.matching {
                            FilterMatch::All if filter.conditions.is_empty() => {
                                "No condition: the filter matches every element."
                            }
                            FilterMatch::All => "An element matches when every condition holds.",
                            FilterMatch::Any => "An element matches when any condition holds.",
                        })
                        .size(11.0)
                        .color(palette.muted),
                    );
                });
            });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            save = theme::button(ui, theme::Kind::Primary, "Save filter", true).clicked();
            delete = previous.is_some()
                && theme::button(ui, theme::Kind::Secondary, "Delete", true).clicked();
            back = theme::button(ui, theme::Kind::Secondary, "Back", true).clicked();
        });
        self.views.filter_edit = Some((filter.clone(), previous.clone()));
        if let Some(target) = switch_to {
            self.open_filter_editor(target);
            return;
        }
        if back {
            self.views.filter_edit = None;
            self.views.note = None;
            return;
        }
        if delete && let Some(name) = previous {
            match self.views.book.remove_filter(&name) {
                Ok(changed) => {
                    self.views
                        .form
                        .overrides
                        .retain(|o| o.filter.to_lowercase() != name.to_lowercase());
                    self.persist_views();
                    self.views.filter_edit = None;
                    self.refresh_filter_overlays();
                    self.view_note(Ok(format!(
                        "Deleted the filter “{name}”; {changed} view(s) no longer use it."
                    )));
                }
                Err(e) => self.view_note(Err(e.to_string())),
            }
            return;
        }
        if save {
            filter.name = filter.name.trim().to_owned();
            let new = previous.is_none();
            match self
                .views
                .book
                .save_filter(filter.clone(), previous.as_deref())
            {
                Ok(()) => {
                    // A rename follows into the form the panel goes back to.
                    if let Some(old) = &previous {
                        for o in &mut self.views.form.overrides {
                            if o.filter.to_lowercase() == old.to_lowercase() {
                                o.filter.clone_from(&filter.name);
                            }
                        }
                    }
                    let joins = new
                        && !matches!(self.views.subject, Subject::FreeView(_))
                        && !self
                            .views
                            .form
                            .overrides
                            .iter()
                            .any(|o| o.filter == filter.name)
                        && self.views.form.overrides.len()
                            < beamcraft_engine::view_filter::MAX_OVERRIDES;
                    if joins {
                        self.views
                            .form
                            .overrides
                            .push(beamcraft_engine::views::FilterOverride::new(&filter.name));
                    }
                    self.persist_views();
                    self.views.filter_edit = None;
                    self.refresh_filter_overlays();
                    self.view_note(Ok(if joins {
                        format!(
                            "Saved the filter “{}”; Apply adds it to the view.",
                            filter.name
                        )
                    } else {
                        format!("Saved the filter “{}”.", filter.name)
                    }));
                }
                Err(e) => self.view_note(Err(e.to_string())),
            }
        }
    }

    /// Builds the overlays again on the next frame: a filter or an override changed.
    pub(crate) fn refresh_filter_overlays(&mut self) {
        self.views.overlays.clear();
    }

    /// Keeps the filter overlays of the open views current: follows the head on screen, takes
    /// finished evaluations in, asks for the rules still missing (on a worker, one batch at a
    /// time) and rebuilds the overlay of a view whose overrides, filters, matches or colour set
    /// changed. Views without overrides need none.
    pub(crate) fn poll_filter_overlays(&mut self) {
        let Some(loaded) = &self.loaded else {
            self.views.overlays.clear();
            return;
        };
        let manifest = loaded.snapshot.pin().revision();
        self.views.matches.follow(loaded.snapshot.token().as_str());
        self.views.matches.poll();
        let base = self.colour.as_ref().map(|(_, o)| std::sync::Arc::clone(o));
        let open: Vec<Uuid7> = self
            .views
            .panes
            .iter()
            .filter_map(|p| p.view)
            .filter(|id| {
                self.views
                    .book
                    .get(id)
                    .is_some_and(|v| !v.overrides.is_empty())
            })
            .collect();
        self.views.overlays.retain(|id, _| open.contains(id));
        let mut wanted = Vec::new();
        for id in open {
            let Some(view) = self.views.book.get(&id) else {
                continue;
            };
            let key = crate::view_overlay::overlay_key(
                view,
                &self.views.book,
                &self.views.matches,
                base.as_ref(),
            );
            let same = self
                .views
                .overlays
                .get(&id)
                .map(|c| (c.key == key, c.complete));
            if same == Some((true, true)) {
                continue;
            }
            let (overlay, missing, refused) = crate::view_overlay::overlay_of(
                view,
                &self.views.book,
                &self.views.matches,
                base.as_deref(),
            );
            let complete = missing.is_empty();
            wanted.extend(missing);
            // Nothing new arrived since it was built: keep it, so the panes keep their scene.
            if same.is_some_and(|(key_same, _)| key_same) {
                continue;
            }
            self.views.overlays.insert(
                id,
                crate::views::ViewOverlay {
                    key,
                    overlay: std::sync::Arc::new(overlay),
                    complete,
                    refused,
                },
            );
        }
        if !wanted.is_empty() {
            self.views
                .matches
                .request(&self.source.store, manifest, wanted);
        }
    }

    fn keep_view(&mut self, view: ModelView) {
        match self.views.book.update(view) {
            Ok(()) => {
                self.persist_views();
            }
            Err(e) => self.view_note(Err(e.to_string())),
        }
    }

    fn copy_view(&mut self, source: &ModelView, name: String, folder: String) {
        let Ok(id) = fresh_id() else {
            self.view_note(Err("no view identity could be made".into()));
            return;
        };
        let mut copy = source.clone();
        copy.id = id;
        copy.name = name;
        copy.folder = folder;
        copy.is_default = false;
        match self.views.book.insert(copy) {
            Ok(()) => {
                self.persist_views();
            }
            Err(e) => self.view_note(Err(e.to_string())),
        }
    }

    /// Closes a view in the session: every pane showing it and its kept camera; the definition
    /// stays.
    fn close_view(&mut self, id: Uuid7) {
        let keys: Vec<u64> = self
            .views
            .panes
            .iter()
            .filter(|p| p.view == Some(id))
            .map(|p| p.key)
            .collect();
        for key in keys {
            self.close_pane(key);
        }
        self.views.cameras.remove(&id);
        self.views.open.retain(|v| *v != id);
    }

    /// The preview of `view`: drawn off screen with the view's own camera, cut, tint and hidden
    /// kinds, kept until the snapshot or the view changes. At most one preview is drawn per
    /// frame (`budget`), and at most [`crate::views::MAX_PREVIEWS`] are kept.
    fn view_preview(&mut self, view: &ModelView, budget: &mut bool) -> Option<egui::TextureId> {
        let loaded = self.loaded.as_ref()?;
        let key = crate::views::preview_key(loaded.snapshot.token().as_str(), view);
        if let Some((drawn, target)) = self.views.previews.get(&view.id)
            && *drawn == key
        {
            return target.texture();
        }
        if !std::mem::take(budget) {
            return self
                .views
                .previews
                .get(&view.id)
                .and_then(|(_, t)| t.texture());
        }
        let origin = loaded.summary.origin_mm;
        let extent = self.view_extent();
        let camera = Camera::from_view(view, origin, extent).ok()?;
        if !self.views.previews.contains_key(&view.id)
            && self.views.previews.len() >= crate::views::MAX_PREVIEWS
            && let Some(oldest) = self.views.previews.keys().next().copied()
            && let Some((_, mut gone)) = self.views.previews.remove(&oldest)
        {
            gone.release(&self.state);
        }
        let (_, target) = self
            .views
            .previews
            .entry(view.id)
            .or_insert_with(|| (0, RenderTarget::empty()));
        let [width, height] = crate::views::PREVIEW_SIZE;
        let aspect = target
            .resize(&self.state, width, height, Some(1), &self.stats)
            .ok()?;
        let hidden = view.hidden_kinds;
        let filtered = if hidden == self.views.shown
            && view.representation == self.views.shown_representation
        {
            None
        } else {
            let overlay = self.colour.as_ref().map(|(_, o)| std::sync::Arc::clone(o));
            crate::scene::Scene::from_snapshot_showing(
                &loaded.snapshot,
                view.representation,
                &loaded.uploaded.resident(),
                overlay.as_deref(),
                hidden,
            )
            .and_then(|scene| {
                crate::render::Uploaded::upload(
                    &self.state.device,
                    &self.state.queue,
                    &scene,
                    Some(&loaded.uploaded),
                )
            })
            .ok()
        };
        let mut camera_view = camera.view(aspect).ok()?;
        camera_view.tint = crate::views::tint_of(Some(view));
        let clip = crate::views::display_clip_gpu(None, Some(view), origin);
        let mode = if view.render_mode == RenderMode::SelectedOnly {
            RenderMode::Shaded
        } else {
            view.render_mode
        };
        target.renderer()?.draw(
            &self.state.device,
            &self.state.queue,
            filtered.as_ref().unwrap_or(&loaded.uploaded),
            camera_view,
            &self.stats,
            mode,
            &clip,
        );
        if let Some((drawn, _)) = self.views.previews.get_mut(&view.id) {
            *drawn = key;
        }
        self.views
            .previews
            .get(&view.id)
            .and_then(|(_, t)| t.texture())
    }

    /// The view panel of the inspector: for a new or a saved view the name, folder and marks,
    /// how a new view is built, and every display property, where nothing changes until Apply;
    /// for the free 3D view its display and "Save as view".
    pub(crate) fn view_panel(&mut self, ui: &mut egui::Ui) {
        if self.views.filter_edit.is_some() {
            self.filter_editor(ui);
            return;
        }
        if matches!(self.views.subject, Subject::FreeView(_)) && self.views.active().is_some() {
            // The active pane switched to a saved view: the panel follows it.
            self.show_view_properties();
        }
        let free = matches!(self.views.subject, Subject::FreeView(_));
        let mut submit = false;
        let mut reset = false;
        let mut all_appearance = false;
        let mut restart_pick = false;
        let mut copy_from: Option<Uuid7> = None;
        let busy = self.views.job.is_some();
        let model_bounds = self
            .loaded
            .as_ref()
            .and_then(|l| l.snapshot.engineering_bounds());
        let selection_bounds = self
            .editor
            .selected()
            .and_then(|s| beamcraft_engine::ElementId::parse(&s.id).ok())
            .and_then(|id| {
                self.loaded
                    .as_ref()
                    .and_then(|l| l.snapshot.element_bounds(&id).ok())
            });
        let grids: Vec<(String, Vec<String>)> = self
            .grid_scene
            .query_grids
            .iter()
            .map(|g| {
                let labels = beamcraft_engine::grid_query::segments(g)
                    .map(|s| s.into_iter().map(|l| l.label).collect())
                    .unwrap_or_default();
                (g.name.clone(), labels)
            })
            .collect();
        let sources: Vec<(Uuid7, String)> = self
            .views
            .book
            .views()
            .iter()
            .map(|v| (v.id, v.name.clone()))
            .collect();
        let picking = self.views.picking.clone();
        let mut mixed = std::collections::BTreeSet::new();
        let multi = self.views.selected.len() > 1
            && self
                .views
                .form
                .id
                .is_some_and(|id| self.views.selected.contains(&id));
        if multi && let Some(primary) = self.views.form.id.and_then(|id| self.views.book.get(&id)) {
            let baseline = Form::from_view(primary);
            for other in self
                .views
                .selected
                .iter()
                .filter_map(|id| self.views.book.get(id))
            {
                baseline.mixed_with(&Form::from_view(other), &mut mixed);
            }
        }
        let default_locked = self
            .views
            .form
            .id
            .and_then(|id| self.views.book.get(&id))
            .is_some_and(|v| v.is_default);
        // The action bar keeps one height: the outcome goes to the status bar, so the buttons
        // stay pinned at the bottom whatever was said.
        let footer = 40.0;
        let header = {
            let shown = self.views.form.id.and_then(|id| self.views.book.get(&id));
            let kind = shown.map(crate::views::view_kind);
            TypeBox {
                icon: kind.map_or(theme::Icon::NewView, crate::views::ViewKind::icon),
                kind: match (kind, self.views.subject) {
                    // The model's default view is the 3D view whatever its camera plane: its
                    // isometric camera read as an "Inclined view" (the 562 recheck).
                    (Some(_), _) if shown.is_some_and(|v| v.is_default) => "3D view".to_owned(),
                    (Some(kind), _) => kind_name(kind).to_owned(),
                    (None, Subject::NewView) => "New view".to_owned(),
                    (None, _) => "3D view".to_owned(),
                },
            }
        };
        let folders: Vec<String> = self.views.book.folders().map(str::to_owned).collect();
        let presets = self.preset_choices();
        let filters = self.filter_choices();
        let overlay_state = self
            .views
            .form
            .id
            .and_then(|id| self.views.overlays.get(&id))
            .map_or(OverlayState::default(), |o| OverlayState {
                waiting: !o.complete,
                refused: o.refused.clone(),
            });
        let mut edit_filter: Option<Option<String>> = None;
        let mut chosen_preset: Option<beamcraft_engine::presets::ViewPreset> = None;
        let mut save_preset: Option<String> = None;
        let mut preset_name = self.views.preset_name.clone();
        let preset_field = preset_name.is_some();
        let mut toggle_preset_field = false;
        // The preset manager of the "View preset" drop-down: the names that are the user's own
        // (the environment's are read-only) and what the user asked for in it.
        let own_presets: Vec<String> = self
            .views
            .presets
            .presets()
            .iter()
            .map(|p| p.name.to_lowercase())
            .collect();
        let mut delete_preset: Option<String> = None;
        let mut rename_preset_from: Option<String> = None;
        let mut export_presets_all = false;
        let mut import_presets_file = false;
        let vg_id = egui::Id::unique("view-vg-open");
        let mut vg_open = ui.data(|d| d.get_temp::<bool>(vg_id).unwrap_or(false));
        let display_id = egui::Id::unique("view-display-open");
        let mut display_open = ui.data(|d| d.get_temp::<bool>(display_id).unwrap_or(false));
        let scheme_id = egui::Id::unique("view-scheme-open");
        let mut scheme_open = ui.data(|d| d.get_temp::<bool>(scheme_id).unwrap_or(false));
        egui::ScrollArea::vertical()
            .id_salt("view-form")
            .max_height((ui.available_height() - footer).max(0.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    // The saved view the form edits: a row whose value differs from it is marked.
                    let saved = self
                        .views
                        .form
                        .id
                        .and_then(|id| self.views.book.get(&id))
                        .map(crate::views::Form::from_view);
                    let live_span = self.live_span();
                    if !mixed.is_empty() {
                        section(ui, "Mixed values", false, |ui| {
                            ui.small("Edit a field below or select it here to apply the value shown to all selected views.");
                            for property in &mixed {
                                let mut use_shown = self.views.use_shown.contains(property);
                                if ui.checkbox(&mut use_shown, *property).changed() {
                                    if use_shown { self.views.use_shown.insert(property); }
                                    else { self.views.use_shown.remove(property); }
                                }
                            }
                        });
                    }
                    let form = &mut self.views.form;
                    // The type box at the top, as Revit's properties palette shows the kind of
                    // what is selected: the view's kind and its name.
                    ui.add_space(2.0);
                    // Like the part presets of a beam or a column: picking one fills the form,
                    // every field stays editable, and Apply keeps it.
                    // Tekla's properties panel starts with its preset row: the list of
                    // saved presets and the save button, above every section.
                    let palette = theme::Palette::current(ui);
                    egui::Frame::new()
                        .stroke(egui::Stroke::new(1.0, palette.rule))
                        .fill(palette.surface)
                        .inner_margin(egui::Margin::symmetric(8, 6))
                        .corner_radius(4)
                        .show(ui, |ui| {
                            ui.set_width((ui.available_width() - FIT).max(40.0));
                            ui.horizontal(|ui| {
                                // The view's kind, as Revit's type box shows what is selected.
                                theme::icon(ui, header.icon, 22.0, palette.text);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&header.kind).strong().size(13.0),
                                    )
                                    .truncate(),
                                );
                                // The presets as a drop-down list; the popup is tall enough for the
                                // Export all and Import buttons under the list.
                                egui::ComboBox::from_id_salt("view-presets")
                                    .selected_text("Presets…")
                                    .width((ui.available_width() - 34.0).max(80.0))
                                    .height(600.0)
                                    .show_ui(ui, |ui| {
                                        // The panel is narrow; the list needs room for the name, the
                                        // two icons and the Export all / Import buttons. A right-to-left
                                        // row would take all the width a menu offers, so it is fixed.
                                        ui.set_width(240.0);
                                        ui.horizontal(|ui| {
                                            ui.label(egui::RichText::new("Saved presets").strong());
                                            count_pill(ui, presets.len());
                                        });
                                        if presets.is_empty() {
                                            ui.label(
                                    "No view presets yet. Press + to save this view's display.",
                                );
                                        }
                                        for preset in &presets {
                                            let own =
                                                own_presets.contains(&preset.name.to_lowercase());
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .button(&preset.name)
                                                    .on_hover_text("Fill the form from this preset")
                                                    .clicked()
                                                {
                                                    chosen_preset = Some(preset.clone());
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if own {
                                                            if small_icon(
                                                                ui,
                                                                theme::Icon::Delete,
                                                                "Delete this preset",
                                                            )
                                                            .clicked()
                                                            {
                                                                delete_preset =
                                                                    Some(preset.name.clone());
                                                            }
                                                            if small_icon(
                                                                ui,
                                                                theme::Icon::Rename,
                                                                "Rename this preset",
                                                            )
                                                            .clicked()
                                                            {
                                                                rename_preset_from =
                                                                    Some(preset.name.clone());
                                                            }
                                                        } else {
                                                            ui.small("environment");
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                        ui.separator();
                                        ui.horizontal(|ui| {
                                            if ui
                                                .button("Export all")
                                                .on_hover_text(
                                                    "Write your presets to a file in a folder",
                                                )
                                                .clicked()
                                            {
                                                export_presets_all = true;
                                            }
                                            if ui
                                                .button("Import…")
                                                .on_hover_text("Add the presets of a file")
                                                .clicked()
                                            {
                                                import_presets_file = true;
                                            }
                                        });
                                    });
                                if theme::icon_toggle(
                                    ui,
                                    theme::Icon::Plus,
                                    "Save this view's display as a view preset",
                                    preset_field,
                                )
                                .clicked()
                                {
                                    toggle_preset_field = true;
                                }
                            });
                        });
                    if form.id.is_none() {
                        ui.separator();
                        ui.label(egui::RichText::new(form.construction.label()).strong());
                        match form.construction {
                            Construction::PlanXy
                            | Construction::ElevationXz
                            | Construction::ElevationYz => {
                                text(ui, "Plane offset (mm)", &mut form.offset)
                            }
                            Construction::TwoPoints
                            | Construction::ThreePoints
                            | Construction::Surface
                            | Construction::SurfaceEdge => {
                                let done = picking.as_ref().map_or(0, Picking::done);
                                ui.label(format!(
                                    "{done} of {} picked in the model",
                                    form.construction.picks()
                                ));
                                if let Some(p) = &picking {
                                    ui.small(p.construction.prompt(p.done()));
                                }
                                restart_pick = ui.button("Restart picking").clicked();
                            }
                            Construction::WorkPlane => {
                                ui.small("The view lies on the current work plane.");
                            }
                            Construction::CurrentCamera => {
                                ui.small("The view keeps the camera as it is now.");
                            }
                            Construction::GridAxes => {
                                if grids.is_empty() {
                                    ui.small("The model has no grid.");
                                }
                                form.grid = form.grid.min(grids.len().saturating_sub(1));
                                egui::ComboBox::from_id_salt("view-grid")
                                    .selected_text(
                                        grids.get(form.grid).map_or("choose…", |(n, _)| n),
                                    )
                                    .show_ui(ui, |ui| {
                                        for (i, (name, _)) in grids.iter().enumerate() {
                                            ui.selectable_value(&mut form.grid, i, name);
                                        }
                                    });
                                ui.horizontal(|ui| {
                                    ui.selectable_value(
                                        &mut form.axis_batch,
                                        AxisBatch::Single,
                                        "One axis",
                                    );
                                    ui.selectable_value(
                                        &mut form.axis_batch,
                                        AxisBatch::Families,
                                        "Batch by family",
                                    );
                                });
                                match form.axis_batch {
                                    AxisBatch::Single => {
                                        let labels = grids
                                            .get(form.grid)
                                            .map(|(_, l)| l.clone())
                                            .unwrap_or_default();
                                        egui::ComboBox::from_id_salt("view-axis")
                                            .selected_text(if form.axis.is_empty() {
                                                "choose an axis"
                                            } else {
                                                form.axis.as_str()
                                            })
                                            .show_ui(ui, |ui| {
                                                for label in labels {
                                                    ui.selectable_value(
                                                        &mut form.axis,
                                                        label.clone(),
                                                        label,
                                                    );
                                                }
                                            });
                                    }
                                    AxisBatch::Families => {
                                        for (i, family) in ["U", "V"].into_iter().enumerate() {
                                            if let (Some(pick), Some(prefix)) =
                                                (form.families.get_mut(i), form.prefixes.get_mut(i))
                                            {
                                                axis_combo(
                                                    ui,
                                                    &format!("view-family-{family}"),
                                                    &format!("{family} axes"),
                                                    pick,
                                                );
                                                text(ui, "Name prefix", prefix);
                                            }
                                        }
                                    }
                                }
                            }
                            Construction::Level => {
                                let mut batch = form.levels.is_some();
                                ui.horizontal(|ui| {
                                    ui.selectable_value(&mut batch, false, "One level");
                                    ui.selectable_value(&mut batch, true, "Batch");
                                });
                                match (batch, form.levels) {
                                    (false, _) => {
                                        form.levels = None;
                                        let known = &self.tools.definitions.levels;
                                        if known.is_empty() {
                                            ui.small(
                                                "No levels yet. Create them under Manage > Levels.",
                                            );
                                        }
                                        crate::kit::prop_row(ui, "Level", |ui| {
                                            egui::ComboBox::from_id_salt("view-level")
                                                .selected_text(form.level.clone())
                                                .show_ui(ui, |ui| {
                                                    for level in crate::levels::sorted(known) {
                                                        ui.selectable_value(
                                                            &mut form.level,
                                                            level.name.clone(),
                                                            format!(
                                                                "{}   {:+} mm",
                                                                level.name, level.elevation_mm
                                                            ),
                                                        );
                                                    }
                                                });
                                        });
                                    }
                                    (true, current) => {
                                        let mut pick = current.unwrap_or(AxisPick::All);
                                        axis_combo(ui, "view-levels", "Levels", &mut pick);
                                        form.levels = Some(pick);
                                    }
                                }
                                ui.small("Batch views are named by the prefix and the level.");
                            }
                            Construction::Part | Construction::Assembly => {
                                let label = match form.side {
                                    SideChoice::Four => "four views",
                                    SideChoice::One(side) => side.as_str(),
                                };
                                egui::ComboBox::from_id_salt("view-side")
                                    .selected_text(label)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut form.side,
                                            SideChoice::Four,
                                            "four views",
                                        );
                                        for side in [
                                            PartSide::Front,
                                            PartSide::Back,
                                            PartSide::Top,
                                            PartSide::Bottom,
                                            PartSide::End,
                                            PartSide::Spatial,
                                        ] {
                                            ui.selectable_value(
                                                &mut form.side,
                                                SideChoice::One(side),
                                                side.as_str(),
                                            );
                                        }
                                    });
                                ui.small("Select the part first; the views frame its geometry.");
                            }
                        }
                        egui::ComboBox::from_id_salt("view-copy-from")
                            .selected_text("Copy display settings from…")
                            .show_ui(ui, |ui| {
                                for (id, name) in &sources {
                                    if ui.button(name).clicked() {
                                        copy_from = Some(*id);
                                    }
                                }
                            });
                    }
                    if let Some(name) = preset_name.as_mut() {
                        // The field takes the whole value column and Save sits under it: the
                        // two on one line left the name a few letters wide.
                        let renaming = self.views.preset_rename.is_some();
                        crate::kit::prop_text_edit(
                            ui,
                            "Preset name",
                            egui::TextEdit::singleline(name)
                                .hint_text("Name of the preset")
                                .char_limit(64),
                        );
                        row(ui, "", |ui| {
                            if ui
                                .button(if renaming { "Rename" } else { "Save preset" })
                                .clicked()
                            {
                                save_preset = Some(name.clone());
                            }
                        });
                    }
                    ui.add_space(4.0);
                    // Identity Data leads the panel: the name, folder and default flag are what
                    // a user sets first and looks for most (as in Tekla's view properties).
                    section(ui, "Identity Data", true, |ui| {
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| o.name != form.name),
                        );
                        ui.add_enabled_ui(!multi, |ui| {
                            crate::kit::prop_text_edit(
                                ui,
                                "View name",
                                egui::TextEdit::singleline(&mut form.name)
                                    .hint_text("Unnamed: temporary")
                                    .char_limit(crate::views::FIELD),
                            )
                            .on_hover_text("A view without a name is temporary: it is not saved");
                        });
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| o.folder != form.folder),
                        );
                        row(ui, "Folder", |ui| {
                            let shown = if form.folder.is_empty() {
                                "(top level)".to_owned()
                            } else {
                                form.folder.clone()
                            };
                            egui::ComboBox::from_id_salt("view-folder")
                                .selected_text(shown)
                                .width((ui.available_width() - FIT).max(40.0))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut form.folder,
                                        String::new(),
                                        "(top level)",
                                    );
                                    for folder in &folders {
                                        ui.selectable_value(
                                            &mut form.folder,
                                            folder.clone(),
                                            folder.as_str(),
                                        );
                                    }
                                });
                        });
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| o.favorite != form.favorite),
                        );
                        row(ui, "Favourite", |ui| {
                            ui.checkbox(&mut form.favorite, "")
                                .on_hover_text("Listed in quick access");
                        });
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| o.default != form.default),
                        );
                        row(ui, "Default view", |ui| {
                            ui.add_enabled(
                                !default_locked && !multi,
                                egui::Checkbox::new(&mut form.default, ""),
                            )
                            .on_hover_text(if default_locked {
                                "The default view: mark another view to move it"
                            } else {
                                "The view the model opens on"
                            });
                        });
                    });
                    ui.add_space(4.0);
                    // As Revit's properties palette: the view's graphics are summarised in the table
                    // and edited in their own windows.
                    section(ui, "Graphics", true, |ui| {
                        let hidden = crate::views::listed_kinds()
                            .filter(|k| !form.hidden.is_visible(*k))
                            .count();
                        let vg = match (form.overrides.len(), hidden) {
                            (0, 0) => "Edit…".to_owned(),
                            (f, h) => format!("Edit… ({f} filters, {h} hidden)"),
                        };
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| {
                                o.hidden != form.hidden || o.overrides != form.overrides
                            }),
                        );
                        if crate::kit::prop_button(ui, "Visibility/Graphics", &vg) {
                            vg_open = !vg_open;
                        }
                        let display = if form.representation
                            == beamcraft_engine::Representation::Simplified
                        {
                            format!("{} · Simplified · Edit…", mode_name(form.mode))
                        } else {
                            format!("{} · Edit…", mode_name(form.mode))
                        };
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| {
                                o.mode != form.mode
                                    || o.representation != form.representation
                                    || o.grids != form.grids
                            }),
                        );
                        if crate::kit::prop_button(ui, "Graphic Display", &display) {
                            display_open = !display_open;
                        }
                        let scheme = if form.color_on {
                            "Override · Edit…".to_owned()
                        } else {
                            "By model · Edit…".to_owned()
                        };
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| {
                                o.color_on != form.color_on
                                    || o.color != form.color
                                    || o.opacity != form.opacity
                            }),
                        );
                        if crate::kit::prop_button(ui, "Color Scheme", &scheme) {
                            scheme_open = !scheme_open;
                        }
                    });
                    section(ui, "Camera", true, |ui| {
                        crate::kit::mark_next_changed(
                            ui,
                            saved
                                .as_ref()
                                .is_some_and(|o| o.projection != form.projection),
                        );
                        row(ui, "Projection", |ui| {
                            egui::ComboBox::from_id_salt("view-projection")
                                .selected_text(match form.projection {
                                    Projection::Orthographic => "Orthographic",
                                    Projection::Perspective => "Perspective",
                                })
                                .width((ui.available_width() - FIT).max(40.0))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut form.projection,
                                        Projection::Orthographic,
                                        "Orthographic",
                                    );
                                    ui.selectable_value(
                                        &mut form.projection,
                                        Projection::Perspective,
                                        "Perspective",
                                    );
                                });
                        });
                        // The height is the pane's zoom and the rotation the saved view's: neither
                        // is typed here. The form follows the zoom, so Apply never re-zooms the
                        // viewport to a height the user zoomed away from.
                        if let Some(live) = &live_span {
                            form.span.clone_from(live);
                        }
                    });
                    section(ui, "Extents", true, |ui| {
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| {
                                o.depth_on != form.depth_on || o.depth != form.depth
                            }),
                        );
                        row(ui, "Depth", |ui| {
                            let label = if form.depth_on {
                                "Limited"
                            } else {
                                "Unlimited"
                            };
                            egui::ComboBox::from_id_salt("view-depth")
                                .selected_text(label)
                                .width((ui.available_width() - FIT).max(40.0))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut form.depth_on, false, "Unlimited");
                                    ui.selectable_value(&mut form.depth_on, true, "Limited");
                                });
                        });
                        if form.depth_on {
                            let [above, below] = &mut form.depth;
                            text(ui, "Towards, mm", above);
                            text(ui, "Behind, mm", below);
                            crate::kit::mark_next_changed(
                                ui,
                                saved.as_ref().is_some_and(|o| o.beyond != form.beyond),
                            );
                            {
                                use beamcraft_engine::views::DepthBeyond;
                                crate::kit::prop_choice(
                                    ui,
                                    "view-beyond",
                                    "Beyond depth",
                                    &mut form.beyond,
                                    &[
                                        (DepthBeyond::Cut, "Cut parts"),
                                        (DepthBeyond::Transparent, "Show transparent"),
                                    ],
                                );
                            }
                        }
                        crate::kit::mark_next_changed(
                            ui,
                            saved.as_ref().is_some_and(|o| o.area != form.area),
                        );
                        row(ui, "Work area", |ui| {
                            let label = if form.area.is_some() {
                                "Box"
                            } else {
                                "Whole model"
                            };
                            let mut area = None;
                            egui::ComboBox::from_id_salt("view-area")
                                .selected_text(label)
                                .width((ui.available_width() - FIT).max(40.0))
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(form.area.is_none(), "Whole model")
                                        .clicked()
                                    {
                                        form.area = None;
                                    }
                                    if ui
                                        .add_enabled(
                                            model_bounds.is_some(),
                                            egui::Button::selectable(false, "Bounds of the model"),
                                        )
                                        .clicked()
                                    {
                                        area = model_bounds;
                                    }
                                    if ui
                                        .add_enabled(
                                            selection_bounds.is_some(),
                                            egui::Button::selectable(
                                                false,
                                                "Bounds of the selection",
                                            ),
                                        )
                                        .clicked()
                                    {
                                        area = selection_bounds;
                                    }
                                });
                            if let Some(b) = area {
                                form.area =
                                    beamcraft_engine::views::WorkArea::new(b.min, b.max).ok();
                            }
                        });
                    });
                    // Visibility/Graphics overrides, as Revit edits them in their own dialog:
                    // the element kinds the view shows and its filters.
                    let mut open = vg_open;
                    crate::kit::dialog(
                        "Visibility / Graphics",
                        "view-vg-window",
                        &mut open,
                        ui.ctx(),
                    )
                    .show(ui.ctx(), |ui| {
                        crate::kit::section(ui, "vg", "Model categories", true, |ui| {
                            for kind in crate::views::listed_kinds() {
                                let mut visible = form.hidden.is_visible(kind);
                                if ui.checkbox(&mut visible, kind.as_token()).changed() {
                                    form.hidden = if visible {
                                        form.hidden.showing(kind)
                                    } else {
                                        form.hidden.hiding(kind)
                                    };
                                }
                            }
                        });
                        crate::kit::section(ui, "vg", "Filters", true, |ui| {
                            filters_table(
                                ui,
                                &mut form.overrides,
                                &filters,
                                &overlay_state,
                                &mut edit_filter,
                            );
                        });
                        ui.add_space(crate::kit::SPACE_S);
                        ui.label(
                            egui::RichText::new("Changes apply to the view with Apply.")
                                .size(11.0)
                                .color(theme::Palette::current(ui).muted),
                        );
                    });
                    vg_open = open;
                    let mut open = display_open;
                    crate::kit::dialog(
                        "Graphic Display Options",
                        "view-display-window",
                        &mut open,
                        ui.ctx(),
                    )
                    .show(ui.ctx(), |ui| {
                        crate::kit::section(ui, "display", "Model display", true, |ui| {
                            row(ui, "Visual style", |ui| {
                                egui::ComboBox::from_id_salt("view-mode")
                                    .selected_text(mode_name(form.mode))
                                    .width((ui.available_width() - FIT).max(40.0))
                                    .show_ui(ui, |ui| {
                                        for mode in RenderMode::ALL {
                                            ui.selectable_value(
                                                &mut form.mode,
                                                mode,
                                                mode_name(mode),
                                            );
                                        }
                                    });
                            });
                            row(ui, "Geometry", |ui| {
                                let label = |rep| match rep {
                                    beamcraft_engine::Representation::Full => "Full (exact)",
                                    beamcraft_engine::Representation::Simplified => {
                                        "Simplified (fast)"
                                    }
                                    _ => "Custom",
                                };
                                egui::ComboBox::from_id_salt("view-representation")
                                    .selected_text(label(form.representation))
                                    .width((ui.available_width() - FIT).max(40.0))
                                    .show_ui(ui, |ui| {
                                        for rep in beamcraft_engine::Representation::ALL {
                                            ui.selectable_value(
                                                &mut form.representation,
                                                rep,
                                                label(rep),
                                            );
                                        }
                                    })
                                    .response
                                    .on_hover_text(
                                        "Simplified skips holes and fine cuts in display geometry for faster rendering; snaps and quantities stay exact.",
                                    );
                            });
                            row(ui, "Grids", |ui| {
                                ui.checkbox(&mut form.grids, "Shown");
                            });
                        });
                    });
                    display_open = open;
                    let mut open = scheme_open;
                    crate::kit::dialog("Color Scheme", "view-scheme-window", &mut open, ui.ctx())
                        .show(ui.ctx(), |ui| {
                            crate::kit::section(ui, "scheme", "Model colour", true, |ui| {
                                row(ui, "Colour", |ui| {
                                    ui.checkbox(&mut form.color_on, "Override");
                                    if form.color_on {
                                        ui.color_edit_button_rgb(&mut form.color);
                                    }
                                });
                                row(ui, "Opacity", |ui| {
                                    ui.add(
                                        egui::Slider::new(&mut form.opacity, 0.0..=1.0)
                                            .fixed_decimals(2),
                                    );
                                });
                                if form.id.is_some() {
                                    row(ui, "", |ui| {
                                        let link = egui::RichText::new("Use in every view")
                                            .size(11.0)
                                            .color(theme::Palette::current(ui).link);
                                        if ui
                                            .add(egui::Button::new(link).frame(false))
                                            .on_hover_text(
                                                "Give every view this colour and opacity",
                                            )
                                            .clicked()
                                        {
                                            all_appearance = true;
                                        }
                                    });
                                }
                            });
                        });
                    scheme_open = open;
                });
            });
        ui.data_mut(|d| {
            d.insert_temp(vg_id, vg_open);
            d.insert_temp(display_id, display_open);
            d.insert_temp(scheme_id, scheme_open);
        });
        ui.add_space(4.0);
        let mut cancel = false;
        // A saved view changes only on Apply; the buttons wake up with the first edit.
        let dirty = !self.views.use_shown.is_empty()
            || self
                .views
                .form
                .id
                .and_then(|id| self.views.book.get(&id))
                .is_none_or(|v| self.views.form != crate::views::Form::from_view(v));
        // The views an Apply changes: the edited one and, when it is selected, every other
        // selected view.
        let together = match self.views.form.id {
            Some(id) if self.views.selected.contains(&id) => self.views.selected.len(),
            Some(_) => 1,
            None => 0,
        };
        if together > 1 {
            ui.small(format!(
                "Apply changes the edited properties on all {together} selected views."
            ));
        }
        ui.horizontal(|ui| {
            let waiting = self
                .views
                .picking
                .as_ref()
                .is_some_and(|p| p.done() < p.construction.picks());
            let apply = theme::button(
                ui,
                theme::Kind::Primary,
                if free { "Save as view" } else { "Apply" },
                !busy && !waiting && dirty,
            );
            submit = if self.views.form.id.is_none() {
                apply.on_hover_text(if free {
                    "Keep the 3D view as a saved view"
                } else {
                    "Create the view"
                })
            } else if together > 1 {
                apply.on_hover_text(format!(
                    "Apply the changed properties to all {together} selected views"
                ))
            } else {
                apply
            }
            .clicked();
            reset = self.views.form.id.is_some()
                && theme::button(ui, theme::Kind::Secondary, "Reset", !busy && dirty).clicked();
            cancel = theme::button(ui, theme::Kind::Secondary, "Close", true).clicked();
            if busy {
                ui.spinner();
            }
        });
        if cancel {
            self.views.picking = None;
            self.set_bench(Bench::Select);
            return;
        }
        if let Some(source) = copy_from.and_then(|id| self.views.book.get(&id).cloned()) {
            self.views.form.copy_display(&source);
        }
        if toggle_preset_field && preset_field {
            // Closing the name field also ends a rename in progress.
            self.views.preset_rename = None;
        }
        self.views.preset_name = if toggle_preset_field {
            (!preset_field).then(|| self.views.form.name.trim().to_owned())
        } else {
            preset_name
        };
        if let Some(preset) = chosen_preset {
            self.views.form.copy_preset(&preset);
            self.view_note(Ok(format!(
                "Filled from the view preset “{}”; Apply keeps it.",
                preset.name
            )));
        }
        if let Some(name) = delete_preset {
            self.delete_user_preset(&name);
        }
        if let Some(old) = rename_preset_from {
            // The name field opens with the current name; Save then renames instead of adding.
            self.views.preset_name = Some(old.clone());
            self.views.preset_rename = Some(old);
        }
        if export_presets_all {
            if self.views.presets.is_empty() {
                self.view_note(Err("You have no view presets to export.".into()));
            } else {
                self.browse(ui.ctx(), super::Browse::ExportViewPresets);
            }
        }
        if import_presets_file {
            self.browse(ui.ctx(), super::Browse::ImportViewPresets);
        }
        if let Some(name) = save_preset {
            if let Some(old) = self.views.preset_rename.take() {
                self.rename_user_preset(&old, &name);
            } else {
                self.save_preset_from_form(&name);
            }
        }
        if let Some(target) = edit_filter {
            self.open_filter_editor(target);
        }
        if restart_pick {
            let construction = self.views.form.construction;
            self.views.form.picked = false;
            self.views.picking = Some(Picking {
                construction,
                ..Picking::default()
            });
        }
        if reset && let Some(id) = self.views.form.id {
            self.edit_view(id);
        }
        if all_appearance {
            let color = self
                .views
                .form
                .color_on
                .then(|| self.views.form.color.map(f64::from));
            let opacity = f64::from(self.views.form.opacity).clamp(0.0, 1.0);
            let all: Vec<ModelView> = self.views.book.views().to_vec();
            for mut view in all {
                view.color = color;
                view.opacity = opacity;
                if let Err(e) = self.views.book.update(view) {
                    self.view_note(Err(e.to_string()));
                }
            }
            self.persist_views();
        }
        if submit {
            self.submit_view();
        }
    }

    /// Opens a pane on `view` (or the free 3D view) and focuses it, up to [`MAX_WINDOWS`] panes
    /// in all. A view brings its session camera, or one built from its definition; the free 3D
    /// view copies the active pane's camera. Before the first work-area frame the pane is left
    /// unplaced, and that frame places it.
    pub(crate) fn open_pane(&mut self, id: Option<Uuid7>) {
        if self.views.panes.len() >= MAX_WINDOWS {
            self.view_note(Err(format!(
                "At most {MAX_WINDOWS} view windows are open at once."
            )));
            return;
        }
        let id = id.or_else(|| self.default_view_id());
        let view = id.and_then(|id| self.views.book.get(&id)).cloned();
        let active_camera = self.views.active_pane().map(|p| p.camera);
        let camera = match &view {
            // The default view starts where the user is looking; the others where they were.
            Some(view) => match self.views.cameras.get(&view.id).copied() {
                Some(camera) => Ok(camera),
                None => match active_camera.filter(|_| view.is_default) {
                    Some(camera) => Ok(camera),
                    None => Camera::from_view(view, self.view_origin(), self.view_extent()),
                },
            },
            None => active_camera.map_or_else(|| Camera::new([0.0; 3], 1000.0, 1.6), Ok),
        };
        let camera = match camera {
            Ok(camera) => camera,
            Err(e) => {
                self.view_note(Err(e.to_string()));
                return;
            }
        };
        let from = self.views.active_pane().map(|p| p.view);
        self.views.pane_serial = self.views.pane_serial.saturating_add(1);
        let key = self.views.pane_serial;
        // The tab layout places it: a new tab of the active group (see `apply_layout`).
        let pane = ViewPane::new(view.as_ref(), camera, key);
        self.views.panes.push(pane);
        if let Some(view) = view
            && !self.views.open.contains(&view.id)
        {
            self.views.open.push(view.id);
        }
        self.pane_focused(from);
    }

    /// Opens `id` (or the default view) in a new tab group on the right of the active one, so
    /// two views sit side by side.
    pub(crate) fn open_beside(&mut self, id: Option<Uuid7>) {
        let group = self.views.dock.active_group();
        let before = self.views.panes.len();
        self.open_pane(id);
        if self.views.panes.len() == before {
            return;
        }
        if let (Some(key), Some(group)) = (self.views.panes.last().map(|p| p.key), group) {
            self.views.dock.insert(
                key,
                crate::dock::Drop::Beside(group, crate::dock::Side::Right),
            );
            self.views.dock.select(key);
        }
        if let Some(area) = self.views.area {
            self.apply_layout(area);
        }
    }

    /// Closes every view tab but the active one, as Revit's Close Inactive does.
    pub(crate) fn close_inactive(&mut self) {
        let active = self.views.active_pane().map(|p| p.key);
        let others: Vec<u64> = self
            .views
            .panes
            .iter()
            .map(|p| p.key)
            .filter(|k| Some(*k) != active)
            .collect();
        for key in others {
            self.close_pane(key);
        }
    }

    /// Makes pane `key` the active one: raises it to the top and installs its view's plane as
    /// the input frame (the free 3D view gets its own work plane back).
    pub(crate) fn focus_pane(&mut self, key: u64) {
        let Some(at) = self.views.panes.iter().position(|p| p.key == key) else {
            return;
        };
        if at + 1 == self.views.panes.len() {
            return;
        }
        let from = self.views.active_pane().map(|p| p.view);
        let pane = self.views.panes.remove(at);
        self.views.panes.push(pane);
        self.pane_focused(from);
    }

    /// Closes pane `key`: its view keeps the camera for the session, its target is freed, and
    /// the pane under it becomes active. The last pane may be closed.
    pub(crate) fn close_pane(&mut self, key: u64) {
        let Some(at) = self.views.panes.iter().position(|p| p.key == key) else {
            return;
        };
        let was_active = at + 1 == self.views.panes.len();
        let mut pane = self.views.panes.remove(at);
        if let Some(id) = pane.view {
            self.views.cameras.insert(id, pane.camera);
        }
        pane.target.release(&self.state);
        if self.views.focus_press == Some(key) {
            self.views.focus_press = None;
        }
        if was_active {
            self.pane_focused(Some(pane.view));
        }
    }

    /// The input frame and display follow a newly active pane. `from` is the view of the pane
    /// that was active before (`Some(None)` a pane without a view, `None` no pane at all). No
    /// view, the default view and an inclined view leave the model's own work plane; a plan or an
    /// elevation installs its plane (see `installs_plane`). A plane change cancels an unfinished
    /// view pick and the tool drafts, as `activate_view` does.
    fn pane_focused(&mut self, from: Option<Option<Uuid7>>) {
        let to = self.views.active_pane().map(|p| p.view);
        let default = self.default_view_id();
        let free = |views: &crate::views::Views, id: Option<Uuid7>| {
            id.is_none()
                || id == default
                || id
                    .and_then(|id| views.book.get(&id))
                    .is_some_and(|view| !Self::installs_plane(view))
        };
        let plane_of = |views: &crate::views::Views, id: Option<Uuid7>| {
            id.and_then(|id| views.book.get(&id))
                .and_then(Self::input_plane_of)
                .flatten()
        };
        let from_view = from.flatten();
        let to_view = to.flatten();
        let mut changed = false;
        match (free(&self.views, from_view), free(&self.views, to_view)) {
            // Free to view: the free work plane is kept until a free view comes back.
            (true, false) => {
                if let Some(plane) = plane_of(&self.views, to_view) {
                    self.views_input = Some(self.tools.plane);
                    self.install_plane(Some(plane));
                    changed = true;
                }
            }
            // View to free (or to no pane): the free work plane comes back.
            (false, true) => {
                if let Some(plane) = self.views_input.take() {
                    self.install_plane(plane);
                    changed = true;
                }
            }
            // View to view: only a different plane is installed.
            (false, false) => {
                let next = plane_of(&self.views, to_view);
                if next.is_some() && next != plane_of(&self.views, from_view) {
                    self.install_plane(next);
                    changed = true;
                }
            }
            (true, true) => {}
        }
        if changed {
            self.tool_note = None;
            if self.views.picking.take().is_some() {
                self.view_note(Ok("The view pick was cancelled.".into()));
            }
        }
        self.clear_member_preview();
        self.plate_hover = None;
        if self.views.shown != self.views.active_hidden()
            || self.views.shown_representation != self.views.active_representation()
        {
            self.recolour();
        }
        if self.bench == Bench::View && self.views.subject != Subject::NewView {
            self.show_view_properties();
        }
    }
}

/// The reach of an orthographic eye over a scene: twice its diagonal, at least a metre.
pub(super) fn scene_reach(summary: &crate::scene::SceneSummary) -> f32 {
    let [a, b, c] = summary.min;
    let [d, e, f] = summary.max;
    ((d - a).hypot(e - b).hypot(f - c) * 2.0).max(1000.0)
}

/// What the type box at the top of the view properties shows.
struct TypeBox {
    icon: theme::Icon,
    kind: String,
}

/// The name of a display mode, as the visual style of a view.
fn mode_name(mode: RenderMode) -> &'static str {
    match mode {
        RenderMode::Wireframe => "Wireframe",
        RenderMode::Transparent => "Transparent",
        RenderMode::Grey => "Grey shaded",
        RenderMode::Shaded => "Shaded",
        RenderMode::SelectedOnly => "Selected only",
        _ => "Other",
    }
}

/// The kind of a view in a few words, for the type box.
fn kind_name(kind: crate::views::ViewKind) -> &'static str {
    match kind {
        crate::views::ViewKind::Plan => "Plan",
        crate::views::ViewKind::Vertical => "Elevation / section",
        crate::views::ViewKind::Inclined => "Inclined view",
    }
}

/// The type box: a framed icon with the view's kind and name beside it, as the top of Revit's
/// properties palette shows the type of what is selected.
fn type_box(ui: &mut egui::Ui, header: &TypeBox) {
    crate::kit::type_box(ui, header.icon, &header.kind);
}

/// What the filters table knows of the evaluation of the shown view's filters.
#[derive(Default)]
struct OverlayState {
    /// Some filters are still being evaluated.
    waiting: bool,
    /// Filters the evaluator refused, with the reason.
    refused: Vec<(String, String)>,
}

/// The view's filters table, as Revit's Visibility/Graphics Filters tab: one row per filter in
/// order (the first whose filter matches an element decides) with whether what it matches is
/// visible, its colour and its transparency, and buttons to reorder or remove it; under it the
/// filters that can be added, and a new filter. A click on a filter's name edits the filter.
fn filters_table(
    ui: &mut egui::Ui,
    overrides: &mut Vec<beamcraft_engine::views::FilterOverride>,
    filters: &[beamcraft_engine::views::ViewFilter],
    state: &OverlayState,
    edit: &mut Option<Option<String>>,
) {
    let palette = theme::Palette::current(ui);
    if overrides.is_empty() {
        ui.label(
            egui::RichText::new("No filters: the view shows every element as it draws it.")
                .size(11.0)
                .color(palette.muted),
        );
    }
    let mut remove = None;
    let mut raise = None;
    let count = overrides.len();
    for (at, o) in overrides.iter_mut().enumerate() {
        let refused = state.refused.iter().find(|(name, _)| *name == o.filter);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.checkbox(&mut o.visible, "")
                .on_hover_text("Visible: unchecked hides what the filter matches");
            let name = egui::RichText::new(&o.filter)
                .size(12.0)
                .color(if refused.is_some() {
                    palette.error
                } else if o.visible {
                    palette.text
                } else {
                    palette.muted
                });
            let label = ui
                .add(
                    egui::Label::new(name)
                        .truncate()
                        .sense(egui::Sense::click()),
                )
                .on_hover_text(match refused {
                    Some((_, reason)) => format!("Not applied: {reason}"),
                    None => "Click to edit the filter".to_owned(),
                });
            if label.clicked() {
                *edit = Some(Some(o.filter.clone()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::icon_toggle(ui, theme::Icon::Close, "Remove from the view", false)
                    .clicked()
                {
                    remove = Some(at);
                }
                if at > 0
                    && ui
                        .small_button("↑")
                        .on_hover_text("Earlier: decides first")
                        .clicked()
                {
                    raise = Some(at);
                }
                let mut percent = (o.transparency * 100.0).round();
                if ui
                    .add_enabled(
                        o.visible,
                        egui::DragValue::new(&mut percent)
                            .range(0.0..=100.0)
                            .speed(1.0)
                            .suffix(" %"),
                    )
                    .on_hover_text("Transparency (seen in the transparent display)")
                    .changed()
                {
                    o.transparency = (percent / 100.0).clamp(0.0, 1.0);
                }
                let mut colour = o.color.map_or([0.85, 0.45, 0.2], |c| c.map(|v| v as f32));
                if o.color.is_some() && ui.color_edit_button_rgb(&mut colour).changed() {
                    o.color = Some(colour.map(f64::from));
                }
                let mut coloured = o.color.is_some();
                if ui
                    .add_enabled(o.visible, egui::Checkbox::without_text(&mut coloured))
                    .on_hover_text("Colour what the filter matches")
                    .changed()
                {
                    o.color = coloured.then(|| colour.map(f64::from));
                }
            });
        });
    }
    if let Some(at) = remove
        && at < overrides.len()
    {
        overrides.remove(at);
    }
    if let Some(at) = raise
        && at > 0
        && at < overrides.len()
    {
        overrides.swap(at, at - 1);
    }
    ui.horizontal(|ui| {
        let unused: Vec<&beamcraft_engine::views::ViewFilter> = filters
            .iter()
            .filter(|f| {
                !overrides
                    .iter()
                    .any(|o| o.filter.to_lowercase() == f.name.to_lowercase())
            })
            .collect();
        ui.add_enabled_ui(
            !unused.is_empty() && count < beamcraft_engine::view_filter::MAX_OVERRIDES,
            |ui| {
                egui::ComboBox::from_id_salt("view-add-filter")
                    .selected_text("Add filter…")
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for filter in &unused {
                            if ui.button(&filter.name).clicked() {
                                overrides.push(beamcraft_engine::views::FilterOverride::new(
                                    &filter.name,
                                ));
                            }
                        }
                    });
            },
        );
        if ui.button("New filter…").clicked() {
            *edit = Some(None);
        }
    });
    if state.waiting {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.small("Finding what the filters match…");
        });
    }
}

/// The field choices of the filter editor.
const FIELDS: [(&str, &str); 4] = [
    ("type", "Type"),
    ("name", "Name"),
    ("class", "Class"),
    ("attribute", "Attribute"),
];

/// The operators a field takes, with their labels.
fn operators(
    field: &beamcraft_engine::views::FilterField,
) -> Vec<(beamcraft_engine::filter::Operator, &'static str)> {
    use beamcraft_engine::filter::Operator as Op;
    use beamcraft_engine::views::FilterField;
    let text = [
        (Op::Eq, "equals"),
        (Op::Ne, "does not equal"),
        (Op::Contains, "contains"),
        (Op::StartsWith, "starts with"),
    ];
    let ordered = [
        (Op::Eq, "equals"),
        (Op::Ne, "does not equal"),
        (Op::Lt, "is less than"),
        (Op::Le, "is at most"),
        (Op::Gt, "is greater than"),
        (Op::Ge, "is at least"),
    ];
    match field {
        FilterField::Type | FilterField::Name => text.to_vec(),
        FilterField::Class => ordered.to_vec(),
        FilterField::Attribute(_) => {
            let mut all = ordered.to_vec();
            all.extend(text.into_iter().skip(2));
            all
        }
    }
}

/// What every row of one browser frame shares: the listed order (for Shift ranges) and the
/// names of the view presets a row's menu can apply.
pub(crate) struct BrowserContext<'a> {
    order: &'a [Uuid7],
    presets: &'a [String],
}

/// What a browser click asks for; run after the browser releases its borrows.
pub(crate) enum BrowserAction {
    Click(Uuid7, bool, bool, Vec<Uuid7>),
    Activate(Uuid7),
    Window(Uuid7),
    Properties(Uuid7),
    Favorite(Uuid7),
    SetDefault(Uuid7),
    Duplicate(Uuid7),
    NewFolder(String),
    ApplyPreset(Uuid7, String),
    SavePreset(Uuid7),
    Close(Uuid7),
    Delete(Uuid7),
    ConfirmDelete(Uuid7),
    DeleteFolder(String),
    /// Starts renaming the folder with this stored path in place.
    StartRename(String),
    /// Drops the rename in progress.
    CancelRename,
    /// Renames the folder (stored path) to the typed name, in the same parent.
    RenameFolder(String, String),
    OpenAll(Vec<Uuid7>),
    CloseAll(Vec<Uuid7>),
    Move(Uuid7, String),
}

#[cfg(test)]
mod tests {
    use super::App;
    use beamcraft_engine::RenderMode;

    #[test]
    fn saved_level_views_resolve_and_persist_without_the_cli() {
        use beamcraft_commands::worker::{EditLevel, LevelEdit, edit_level_at};
        use beamcraft_engine::views::AxisPick;
        use beamcraft_host::control::Cancellation;

        let mut app = super::super::tests::headless().expect("a graphics adapter is required");
        let store = app.source.config_dir.as_ref().unwrap().join("view-store");
        std::fs::create_dir(&store).unwrap();
        app.source.store = store.clone();
        let worker = crate::command::model_worker().unwrap();
        let control = crate::command::control_for(Cancellation::default()).unwrap();
        edit_level_at(
            &worker,
            EditLevel {
                store: store.clone(),
                actor: None,
                edit: LevelEdit::Create {
                    elevations: "-1000 1000 3000".into(),
                    names: "Basement, Ground, Upper".into(),
                },
            },
            &control,
        )
        .unwrap();
        let form = crate::views::Form {
            name: "Plans".into(),
            construction: crate::views::Construction::Level,
            levels: Some(AxisPick::All),
            ..crate::views::Form::default()
        };
        app.run_store_view(&form).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.views.job.is_some() && std::time::Instant::now() < deadline {
            app.poll_view_job();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(app.views.job.is_none(), "the view plan did not finish");
        let book = crate::views::load(&store).unwrap();
        for (name, elevation) in [
            ("Plans Basement", -1000.0),
            ("Plans Ground", 0.0),
            ("Plans Upper", 3000.0),
        ] {
            let view = book.find(name).expect("the model view should be saved");
            assert_eq!(view.plane.origin(), [0.0, 0.0, elevation]);
        }
        std::fs::remove_dir_all(store).unwrap();
    }

    /// R and Reload adopt the views file even when the store is unchanged (issue 584 item 5):
    /// a views-only CLI edit must be visible after a refresh, not only after the window's own
    /// next write or a committed revision.
    #[test]
    fn a_reload_adopts_views_only_edits_of_the_file() {
        let Some(mut app) = super::super::tests::headless() else {
            return;
        };
        let cli = super::super::tests::workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("bc-584-adopt-{}-{nanos}", std::process::id()));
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
            "--environment",
            "blank",
        ]);
        run(&[
            "create-member",
            "--store",
            store.to_str().unwrap(),
            "--kind",
            "column",
            "--start",
            "0,0,0",
            "--end",
            "0,0,3500",
            "--profile",
            "H-200x200",
            "--material",
            "Steel",
        ]);
        run(&[
            "save-view",
            "--file",
            crate::views::session_path(&store).to_str().unwrap(),
            "--store",
            store.to_str().unwrap(),
            "--name",
            "Elev",
            "--yaw",
            "-1.0",
            "--pitch",
            "0.45",
            "--target",
            "3000,0,1750",
            "--default",
            "true",
        ]);
        app.source.store = store.clone();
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
        let named = |app: &App, name: &str| {
            app.views
                .book
                .views()
                .iter()
                .find(|v| v.name == name)
                .cloned()
        };
        let elev = named(&app, "Elev").expect("the first refresh lists the file's Elev");
        assert_eq!(elev.render_mode, RenderMode::Shaded);
        // The views-only CLI edits while the window is open, then the R key: the store is
        // unchanged, so no scene is delivered, and the window must take the file's book.
        run(&[
            "update-view",
            "--file",
            crate::views::session_path(&store).to_str().unwrap(),
            "--store",
            store.to_str().unwrap(),
            "--view",
            "Elev",
            "--render-mode",
            "wireframe",
            "--color",
            "1,0,0",
        ]);
        run(&[
            "save-view",
            "--file",
            crate::views::session_path(&store).to_str().unwrap(),
            "--store",
            store.to_str().unwrap(),
            "--name",
            "AgentView",
            "--parallel",
            "xz",
            "--offset",
            "0",
        ]);
        refresh(&mut app);
        let elev = named(&app, "Elev").expect("the reload keeps Elev");
        let agent = named(&app, "AgentView").expect("the reload adopts the added AgentView");
        assert_eq!(elev.render_mode, RenderMode::Wireframe, "{:?}", elev);
        assert_eq!(elev.color, Some([1.0, 0.0, 0.0]), "{:?}", elev);
        assert!(!agent.temporary, "the adopted view is the file's own");
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// An Apply made without R keeps a views-only CLI edit of the same view (the 584 recheck on
    /// master): ticking Favourite on the stale Elev wrote the window's whole copy back, so the
    /// CLI's wireframe and red were lost without a word. The merge lays the window's changed
    /// fields over the file's copy, the form reloads from the merged view, and a second Apply
    /// does not write the stale values back.
    #[test]
    fn an_apply_without_reload_keeps_a_views_only_cli_edit() {
        let Some(mut app) = super::super::tests::headless() else {
            return;
        };
        let cli = super::super::tests::workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("bc-recheck-merge-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("model");
        let views_file = crate::views::session_path(&store);
        let views_file = views_file.to_str().unwrap();
        let store_arg = store.to_str().unwrap();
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
            "--environment",
            "blank",
        ]);
        run(&[
            "create-member",
            "--store",
            store_arg,
            "--kind",
            "column",
            "--start",
            "0,0,0",
            "--end",
            "0,0,3500",
            "--profile",
            "H-200x200",
            "--material",
            "Steel",
        ]);
        run(&[
            "save-view",
            "--file",
            views_file,
            "--store",
            store_arg,
            "--name",
            "Elev",
            "--yaw",
            "-1.0",
            "--pitch",
            "0.45",
            "--target",
            "3000,0,1750",
            "--default",
            "true",
        ]);
        app.source.store = store.clone();
        app.reload();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.reload_job.is_some() && std::time::Instant::now() < deadline {
            app.poll_reload();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.reload_job.is_none(), "the refresh timed out");
        let elev = app
            .views
            .book
            .views()
            .iter()
            .find(|v| v.name == "Elev")
            .cloned()
            .expect("the refresh lists the file's Elev");
        // The views-only CLI edits while the window is open; the window is not refreshed.
        run(&[
            "update-view",
            "--file",
            views_file,
            "--store",
            store_arg,
            "--view",
            "Elev",
            "--render-mode",
            "wireframe",
            "--color",
            "1,0,0",
        ]);
        run(&[
            "save-view",
            "--file",
            views_file,
            "--store",
            store_arg,
            "--name",
            "AgentView",
            "--parallel",
            "xz",
            "--offset",
            "0",
        ]);
        assert_eq!(
            app.views.book.get(&elev.id).unwrap().render_mode,
            RenderMode::Shaded,
            "the window has not seen the edit"
        );
        // Favourite + Apply on the stale view.
        app.edit_view(elev.id);
        app.views.form.favorite = true;
        app.submit_view();
        let saved = crate::views::load(&store).unwrap();
        let file_elev = saved.get(&elev.id).unwrap();
        assert_eq!(
            file_elev.render_mode,
            RenderMode::Wireframe,
            "{file_elev:?}"
        );
        assert_eq!(file_elev.color, Some([1.0, 0.0, 0.0]), "{file_elev:?}");
        assert!(file_elev.favorite, "{file_elev:?}");
        assert!(saved.views().iter().any(|v| v.name == "AgentView"));
        // The form shows the merged view, and the note names the view whose edit was kept.
        assert_eq!(app.views.form.mode, RenderMode::Wireframe);
        assert!(app.views.form.color_on);
        assert!(
            matches!(&app.views.note, Some(Ok(note)) if note.contains("“Elev”")),
            "{:?}",
            app.views.note
        );
        // A second Apply (Favourite off again) keeps the CLI's mode and colour.
        app.views.form.favorite = false;
        app.submit_view();
        let saved = crate::views::load(&store).unwrap();
        let file_elev = saved.get(&elev.id).unwrap();
        assert_eq!(
            file_elev.render_mode,
            RenderMode::Wireframe,
            "{file_elev:?}"
        );
        assert_eq!(file_elev.color, Some([1.0, 0.0, 0.0]), "{file_elev:?}");
        assert!(!file_elev.favorite, "{file_elev:?}");
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Deleting a view frees its kept preview (upstream issue 855): the browser delete removes
    /// the target from the kept previews and releases its egui texture, instead of leaving both
    /// alive until the preview cap evicts the slot.
    #[test]
    fn deleting_a_view_releases_its_preview_texture() {
        let Some(mut app) = super::super::tests::headless() else {
            return;
        };
        let id = beamcraft_model::id::Uuid7::parse("019a7bf0-0000-7000-8000-000000008550").unwrap();
        app.views
            .book
            .insert(beamcraft_engine::views::ModelView::new(
                id,
                "Gone",
                beamcraft_engine::work_plane::WorkPlane::default(),
                3000.0,
            ))
            .unwrap();
        let stats = crate::stats::Stats::default();
        let mut target = crate::panes::RenderTarget::empty();
        target
            .resize(&app.state, 64, 64, Some(1), &stats)
            .expect("the headless adapter builds the preview target");
        let texture = target
            .texture()
            .expect("a built target holds its egui texture");
        assert!(
            app.state.renderer.read().texture(&texture).is_some(),
            "the preview texture is registered before the delete"
        );
        app.views.previews.insert(id, (0, target));
        app.browser_action(super::BrowserAction::ConfirmDelete(id));
        assert!(
            app.views.book.get(&id).is_none(),
            "the view leaves the book"
        );
        assert!(
            !app.views.previews.contains_key(&id),
            "the view leaves no kept preview target"
        );
        assert!(
            app.state.renderer.read().texture(&texture).is_none(),
            "the deleted view's preview texture is freed"
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod spatial_tests {
    use super::spatial_frame;
    use crate::camera::Camera;
    use beamcraft_engine::views::ModelView;
    use beamcraft_model::id::Uuid7;

    #[test]
    fn a_3d_view_sits_on_the_ground_keeps_its_camera_and_cuts_level() {
        let mut orbit = Camera::new([1000.0, 2000.0, 300.0], 20_000.0, 1.0).unwrap();
        orbit.navigate([0.4, -0.3], [0.0, 0.0], 0.0).unwrap();
        let before = orbit.view(1.0).unwrap();
        let (frame, span) = orbit.frame([0.0; 3]).unwrap();
        let (plane, rotation) = spatial_frame(&frame).unwrap();
        assert!(
            plane.normal()[2] > 0.999,
            "the view plane is the ground plane"
        );
        let mut view = ModelView::new(
            Uuid7::parse("019a7bf0-0000-7000-8000-000000000009").unwrap(),
            "3D",
            plane,
            span,
        );
        view.rotation_rad = rotation;
        // Opened again, it is the same free camera, looking the same way.
        let camera = Camera::from_view(&view, [0.0; 3], 50_000.0).unwrap();
        assert!(!camera.is_aligned(), "a 3D view opens as an orbit camera");
        let after = camera.view(1.0).unwrap();
        for (a, b) in [(before.right, after.right), (before.up, after.up)] {
            for (x, y) in a.iter().zip(b) {
                assert!((x - y).abs() < 1e-4, "{a:?} {b:?}");
            }
        }
        // Its depth limit cuts parallel to the ground.
        view.depth = Some([1000.0, 1000.0]);
        for p in view.clipping().unwrap().planes {
            assert!(p.normal[2].abs() > 0.999, "{:?}", p.normal);
        }
    }
}
