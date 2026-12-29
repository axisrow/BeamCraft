// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The work area of the model window: up to eight equal view panes drawn inside the central
//! panel, each a child window with a title bar, a frame, move, resize, maximize and close. The
//! topmost pane is the active one: selection, picking, snapping and every tool work in it, and
//! the accessors here read and write its display state.

use super::{
    App, View, annotation_panel, contour_grips, draw_selection, navigation, target_size,
    viewport_sense, workbench,
};
use crate::edit::{Ray, ndc_of, ray_through};
use crate::panes;
use crate::theme;
use beamcraft_engine::RenderMode;
use beamcraft_model::id::Uuid7;
use egui::{CornerRadius, Stroke, StrokeKind, pos2, vec2};
use std::time::Instant;

/// What a drawn pane hands to the input step.
pub(super) struct PaneDraw {
    /// The pane drawn.
    pub key: u64,
    /// The response of its image.
    pub response: egui::Response,
    /// The camera view it was drawn with.
    pub view: View,
}

/// How the Arrange commands lay the panes out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Arrange {
    /// Every view as a tab of one group, the active one shown.
    Tabs,
    /// One group per view in a square-ish grid: four make 2 x 2.
    Tile,
    /// One group per view, stacked top to bottom.
    TileHorizontal,
    /// One group per view, side by side.
    TileVertical,
    /// Maximize the active group over the work area, or restore the layout.
    ToggleMaximize,
}

/// A view tab being dragged: the key of its pane.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct TabDrag(pub u64);

/// What one tab group asked for this frame, applied after every group is drawn.
pub(super) struct GroupOutcome {
    /// The image of the tab it shows, when the camera made a view.
    draw: Option<PaneDraw>,
    /// A tab whose close glyph was clicked (or middle-clicked).
    close: Option<u64>,
    /// A tab that was clicked or whose body was pressed: it becomes the active pane.
    focus: Option<u64>,
    /// A tab was double-clicked: maximize or restore the group.
    toggle_max: bool,
    /// The tab of the active pane was clicked.
    title_clicked: Option<u64>,
}

/// Width of one tab for `title`, between 96 and 200 points.
fn tab_width(ui: &egui::Ui, title: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(
        title.to_owned(),
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
    (galley.size().x + 44.0).clamp(96.0, 200.0)
}

/// The twelve edges of an axis-aligned box: the selection outline of a body whose snapshot
/// entry carries no semantic features, such as a bolt group's merged mesh (issue 584 item 9).
/// Display bounds only, like any outline — never a quantity.
pub(super) fn box_edges(
    beamcraft_engine::Aabb { min, max }: beamcraft_engine::Aabb,
) -> Vec<[[f64; 3]; 2]> {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    let (a, b, c, d) = ([x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0]);
    let (e, f, g, h) = ([x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]);
    vec![
        [a, b],
        [b, c],
        [c, d],
        [d, a], // the bottom ring
        [e, f],
        [f, g],
        [g, h],
        [h, e], // the top ring
        [a, e],
        [b, f],
        [c, g],
        [d, h], // the four uprights
    ]
}

/// The selection outline of `text` over the snapshot: the body's semantic edges when it has
/// them, otherwise its display bounds' twelve edges — a body without semantic features, such
/// as a bolt group's merged mesh, must still show what is selected (issue 584 item 9).
pub(super) fn selection_edges(
    snapshot: &beamcraft_engine::ViewSnapshot,
    text: &str,
) -> Vec<[[f64; 3]; 2]> {
    let id = beamcraft_engine::ElementId::parse(text).ok();
    id.and_then(|id| beamcraft_engine::query::feature::element_edges(snapshot, &id).ok())
        .or_else(|| {
            id.and_then(|id| snapshot.element_bounds(&id).ok())
                .map(box_edges)
        })
        .unwrap_or_default()
}

/// The centre of an element's bounds in model millimetres: the rotation point while it is
/// selected.
pub(super) fn element_centre(
    snapshot: &beamcraft_engine::ViewSnapshot,
    id: &str,
) -> Option<[f64; 3]> {
    let element = snapshot
        .elements()
        .iter()
        .find(|e| e.id.to_string() == id)?;
    let bounds = element.full.world_bounds;
    let centre: [f64; 3] = std::array::from_fn(|i| {
        let low = bounds.min.get(i).copied().map_or(0.0, f64::from);
        let high = bounds.max.get(i).copied().map_or(0.0, f64::from);
        (low + high) / 2.0
    });
    centre.iter().all(|v| v.is_finite()).then_some(centre)
}

/// The model point a ray meets: the face it hits (an active view hits only what it shows, the
/// display cut hides what it cuts away), else the ground.
pub(super) fn model_point(
    snapshot: &beamcraft_engine::ViewSnapshot,
    shown: Option<&beamcraft_engine::views::ModelView>,
    cut: Option<&beamcraft_engine::view_clipping::Clipping>,
    ray: &crate::edit::Ray,
) -> Option<[f64; 3]> {
    let filter = beamcraft_engine::query::pick::SelectionFilter::ALL;
    let hit = match shown {
        Some(view) => beamcraft_engine::views::pick_visible_except(
            snapshot,
            view,
            ray.origin,
            ray.direction,
            filter,
            &std::collections::BTreeSet::new(),
            cut,
            false,
        )
        .ok()
        .flatten(),
        None => beamcraft_engine::views::pick_kept(
            snapshot,
            ray.origin,
            ray.direction,
            filter,
            &std::collections::BTreeSet::new(),
            cut,
            false,
        )
        .ok()
        .flatten(),
    };
    hit.map(|h| h.point_world_mm)
        .or_else(|| crate::edit::ground_point(ray))
}

/// The orbit (radians) the arrow keys ask for this frame: Ctrl+arrow turns 15 degrees, Shift+arrow
/// 5, as in Tekla; Left/Right turn about the vertical, Up/Down tilt. The keys are consumed so no
/// widget moves its focus with them.
fn arrow_orbit(ui: &egui::Ui) -> [f32; 2] {
    use egui::{Key, Modifiers};
    let mut orbit = [0.0f32; 2];
    ui.ctx().input_mut(|i| {
        for (modifiers, degrees) in [(Modifiers::CTRL, 15.0f32), (Modifiers::SHIFT, 5.0)] {
            let step = degrees.to_radians();
            if i.consume_key(modifiers, Key::ArrowLeft) {
                orbit[0] += step;
            }
            if i.consume_key(modifiers, Key::ArrowRight) {
                orbit[0] -= step;
            }
            if i.consume_key(modifiers, Key::ArrowUp) {
                orbit[1] += step;
            }
            if i.consume_key(modifiers, Key::ArrowDown) {
                orbit[1] -= step;
            }
        }
    });
    orbit
}

/// Draws the rotation point: a ring with a cross in the brand colour.
fn paint_pivot(
    ui: &egui::Ui,
    rect: egui::Rect,
    view: &crate::camera::View,
    origin: [f64; 3],
    point: [f64; 3],
) {
    let Some(at) = crate::grid::project(point, rect, view, origin) else {
        return;
    };
    let painter = ui.painter_at(rect);
    let stroke = Stroke::new(2.0, theme::BRAND);
    painter.circle_stroke(at, 7.0, stroke);
    painter.line_segment([at - vec2(11.0, 0.0), at + vec2(11.0, 0.0)], stroke);
    painter.line_segment([at - vec2(0.0, 11.0), at + vec2(0.0, 11.0)], stroke);
}

/// Draws the area-selection rectangle: solid left to right (inside), dashed right to left
/// (crossing).
pub(super) fn paint_area(ui: &egui::Ui, rect: egui::Rect, area: egui::Rect, crossing: bool) {
    let painter = ui.painter_at(rect);
    let stroke = Stroke::new(1.0, theme::BRAND);
    painter.rect_filled(area, 0.0, theme::BRAND.gamma_multiply(0.08));
    if crossing {
        let [a, b, c, d] = [
            area.left_top(),
            area.right_top(),
            area.right_bottom(),
            area.left_bottom(),
        ];
        painter.add(egui::Shape::dashed_line(&[a, b, c, d, a], stroke, 5.0, 3.0));
    } else {
        painter.rect_stroke(area, 0.0, stroke, egui::StrokeKind::Inside);
    }
}

/// Whether a box seen as `corners` (screen points) is taken by `area`: wholly inside it, or,
/// for a crossing selection, touching it.
pub(super) fn area_takes(area: egui::Rect, corners: &[egui::Pos2], crossing: bool) -> bool {
    if corners.is_empty() {
        return false;
    }
    if crossing {
        let seen = egui::Rect::from_points(corners);
        area.intersects(seen)
    } else {
        corners.iter().all(|p| area.contains(*p))
    }
}

/// The elements an area selection takes: each element's bounds projected to the pane.
fn area_hits(
    snapshot: &beamcraft_engine::ViewSnapshot,
    pane: egui::Rect,
    view: &crate::camera::View,
    origin: [f64; 3],
    area: egui::Rect,
    crossing: bool,
    keep: impl Fn(&beamcraft_engine::ElementKind) -> bool,
) -> Vec<String> {
    let mut ids = Vec::new();
    for element in snapshot.elements() {
        if !keep(&element.kind) {
            continue;
        }
        let b = element.full.world_bounds;
        let (lo, hi) = (b.min.map(f64::from), b.max.map(f64::from));
        let mut corners = Vec::with_capacity(8);
        for i in 0..8u8 {
            let pick =
                |axis: u8, low: f64, high: f64| if i & (1 << axis) == 0 { low } else { high };
            let point = [
                pick(0, lo[0], hi[0]),
                pick(1, lo[1], hi[1]),
                pick(2, lo[2], hi[2]),
            ];
            match crate::grid::project(point, pane, view, origin) {
                Some(at) => corners.push(at),
                None => break,
            }
        }
        if corners.len() == 8 && area_takes(area, &corners, crossing) {
            ids.push(element.id.to_string());
        }
    }
    ids
}

impl App {
    /// Applies an area selection: no modifier replaces the selection, Ctrl adds, Shift toggles.
    /// The last element taken becomes the primary one the panels show.
    fn area_select(
        &mut self,
        area: egui::Rect,
        pane: egui::Rect,
        view: &crate::camera::View,
        crossing: bool,
        ctrl: bool,
        shift: bool,
    ) {
        let Some(loaded) = self.loaded.as_ref() else {
            return;
        };
        let shown = self.views.active_view();
        let hits = area_hits(
            &loaded.snapshot,
            pane,
            view,
            loaded.summary.origin_mm,
            area,
            crossing,
            |kind| {
                *kind != beamcraft_engine::ElementKind::Grid
                    && shown.is_none_or(|v| v.shows_kind(*kind))
            },
        );
        let mut many: Vec<String> = if ctrl || shift {
            let mut now = self.selected_many.clone();
            if now.is_empty()
                && let Some(one) = self.editor.selected()
            {
                now.push(one.id.clone());
            }
            now
        } else {
            Vec::new()
        };
        for id in hits {
            match many.iter().position(|m| *m == id) {
                Some(at) if shift => {
                    many.remove(at);
                }
                Some(_) => {}
                None => many.push(id),
            }
        }
        self.drop_grid_edit();
        self.pending_selection_clicks.clear();
        self.reset_part_properties();
        // The status bar always shows the selection; a note would say it twice.
        self.edit_note = None;
        match many.last().cloned() {
            Some(last) => {
                self.editor.select_id(last);
                // The primary element's details load as a click's do, so the panel shows its
                // properties instead of "details unavailable" and the view's form.
                self.refresh_selection();
            }
            None => self.editor.deselect(),
        }
        self.selected_many = many;
    }

    /// The ids an edit acts on: the area selection when the primary element belongs to it,
    /// else the primary element alone.
    pub(super) fn selection_ids(&self) -> Vec<String> {
        let Some(primary) = self.editor.selected() else {
            return Vec::new();
        };
        if self.selected_many.len() > 1 && self.selected_many.contains(&primary.id) {
            self.selected_many.clone()
        } else {
            vec![primary.id.clone()]
        }
    }

    /// Width over height of the active pane's image; 1.6 without a pane.
    pub(super) fn aspect(&self) -> f32 {
        self.views.active_pane().map_or(1.6, |p| p.target.aspect())
    }

    /// The render mode of the active pane.
    pub(super) fn active_mode(&self) -> RenderMode {
        self.views
            .active_pane()
            .map_or(RenderMode::Shaded, |p| p.mode)
    }

    /// Sets the render mode of the active pane; switching never reloads the scene. The view owns
    /// the display (V12): every pane on it, the stored view and the open View properties form take
    /// the mode too, so the panel tells the truth and an unrelated Apply keeps the switch
    /// (issue 569 item 25).
    pub(super) fn set_active_mode(&mut self, mode: RenderMode) {
        let view = self.views.active_pane().and_then(|p| p.view);
        if let Some(pane) = self.views.active_pane_mut() {
            pane.mode = mode;
        }
        let Some(id) = view else { return };
        if let Some(view) = self.views.book.get_mut(&id) {
            view.render_mode = mode;
        }
        if self.views.form.id == Some(id) {
            self.views.form.mode = mode;
        }
        for pane in self.views.panes.iter_mut().filter(|p| p.view == Some(id)) {
            pane.mode = mode;
        }
    }

    /// Writes a display switch the user made (render mode, grid guides) to the views file, as
    /// Apply in the view's properties does, so it is there when the model is opened again. A
    /// received IFC file and a temporary view keep theirs for the session.
    pub(super) fn save_display_switch(&mut self) {
        let saved = self
            .views
            .active_pane()
            .and_then(|pane| pane.view)
            .and_then(|id| self.views.book.get(&id))
            .is_some_and(|view| !view.temporary);
        if saved && !self.source.read_only() {
            self.persist_views();
        }
    }

    /// Whether the active pane shows its grid guides.
    pub(super) fn grids_shown(&self) -> bool {
        self.views.active_pane().is_some_and(|p| p.grids)
    }

    /// Shows or hides the grid guides of the active pane; the view and the open form follow like
    /// the render mode does (issue 569 item 25).
    pub(super) fn set_grids_shown(&mut self, on: bool) {
        let view = self.views.active_pane().and_then(|p| p.view);
        if let Some(pane) = self.views.active_pane_mut() {
            pane.grids = on;
        }
        let Some(id) = view else { return };
        if let Some(view) = self.views.book.get_mut(&id) {
            view.grids_visible = on;
        }
        if self.views.form.id == Some(id) {
            self.views.form.grids = on;
        }
        for pane in self.views.panes.iter_mut().filter(|p| p.view == Some(id)) {
            pane.grids = on;
        }
    }

    /// Drops the ghost preview of every pane.
    pub(super) fn clear_ghost(&mut self) {
        for pane in &mut self.views.panes {
            if let Some(renderer) = pane.target.renderer_mut() {
                renderer.set_ghost(&self.state.device, &self.state.queue, None);
            }
        }
    }

    /// Hands the ghost preview to the active pane's renderer, the pane the pointer places in.
    pub(super) fn set_active_ghost(&mut self, ghost: Option<&crate::scene::GhostMesh>) {
        if let Some(renderer) = self
            .views
            .panes
            .last_mut()
            .and_then(|p| p.target.renderer_mut())
        {
            renderer.set_ghost(&self.state.device, &self.state.queue, ghost);
        }
    }

    /// Whether the click that focused a pane may also select: Select or View bench, nothing
    /// armed. Otherwise the press only focuses, and the next click places or picks.
    pub(super) fn focus_click_selects(&self) -> bool {
        matches!(
            self.bench,
            workbench::Bench::Select | workbench::Bench::View
        ) && !self.beam_mode
            && !self.plate_mode
            && !self.plane_pick
            && self.views.picking.is_none()
            && self.grid_line.click.is_none()
            && self.two_point.is_none()
    }

    /// The tab order the arrangements start from: the active pane first, then the groups' tabs
    /// in layout order, then any pane the layout has not seen yet.
    fn arrange_order(&self) -> Vec<u64> {
        let dock = &self.views.dock;
        let mut order: Vec<u64> = self
            .views
            .active_pane()
            .map(|p| p.key)
            .into_iter()
            .collect();
        for id in dock.order() {
            if let Some(group) = dock.group(id) {
                order.extend(
                    group
                        .tabs
                        .iter()
                        .filter(|k| !order.contains(k))
                        .copied()
                        .collect::<Vec<_>>(),
                );
            }
        }
        for pane in &self.views.panes {
            if !order.contains(&pane.key) {
                order.push(pane.key);
            }
        }
        order.retain(|k| self.views.panes.iter().any(|p| p.key == *k));
        order
    }

    /// Lays the panes out: every view as tabs of one group, one group per view in a grid, in
    /// strips or in columns (the active view first), or the active group maximized and back.
    /// The rects follow at once when the work area has been laid out before.
    pub(super) fn arrange(&mut self, how: Arrange) {
        let order = self.arrange_order();
        let active = self.views.active_pane().map(|p| p.key);
        let dock = &mut self.views.dock;
        match how {
            Arrange::Tabs => dock.arrange_tabs(&order, active),
            Arrange::Tile => dock.arrange_tiles(&order, None, active),
            Arrange::TileHorizontal => dock.arrange_tiles(&order, Some(false), active),
            Arrange::TileVertical => dock.arrange_tiles(&order, Some(true), active),
            Arrange::ToggleMaximize => {
                dock.sync(&order, active);
                dock.toggle_maximize();
            }
        }
        if let Some(area) = self.views.area {
            self.apply_layout(area);
        }
    }

    /// Follows the panes in the tab layout and gives every pane the rect of its group: the tab
    /// its group shows is `shown`, the others wait behind it.
    pub(super) fn apply_layout(&mut self, area: egui::Rect) {
        let keys: Vec<u64> = self.views.panes.iter().map(|p| p.key).collect();
        let active = self.views.active_pane().map(|p| p.key);
        self.views.dock.sync(&keys, active);
        let layout = self.views.dock.layout(area);
        let maximized = self.views.dock.maximized();
        for pane in &mut self.views.panes {
            let group = self.views.dock.group_of(pane.key);
            let rect = group.and_then(|g| layout.iter().find(|(id, _)| *id == g).map(|(_, r)| *r));
            pane.shown = rect.is_some() && self.views.dock.is_shown(pane.key);
            pane.rect = rect.unwrap_or(area);
            pane.placed = true;
            pane.maximized = maximized.is_some() && maximized == group;
        }
    }

    /// The tabbed work area: the dividers, then each tab group with its strip and the image of
    /// the tab it shows, then focus, tab changes, drops and the active pane's input. With no
    /// pane open it offers to open the default view.
    pub(super) fn work_area(&mut self, ui: &mut egui::Ui, zoom_in: bool, zoom_out: bool) {
        let area = ui.available_rect_before_wrap();
        self.views.area = Some(area);
        // Clicks between panes land here and do nothing.
        let _background = ui.interact(area, egui::Id::unique("work-area"), egui::Sense::click());
        if self.views.panes.is_empty() {
            self.views.dock.sync(&[], None);
            self.empty_work_area(ui, area);
            self.work_area_drops(ui, area);
            return;
        }
        self.apply_layout(area);
        self.views.tabs_drawn.clear();
        let active = self.views.active_pane().map(|p| p.key);
        // A press counts only on the central panel's own layer: a press on a ribbon popup, an
        // inspector combo, Details, the publish dialog, the sheet editor or the command search
        // lying over the work area never focuses a pane.
        let layer = ui.layer_id();
        let dividers = self.views.dock.dividers(area);
        let pressed = ui
            .input(|i| {
                i.pointer
                    .primary_pressed()
                    .then(|| i.pointer.interact_pos())
                    .flatten()
            })
            .filter(|pos| ui.ctx().layer_id_at(*pos) == Some(layer))
            // A press on a divider starts a resize, never a group switch.
            .filter(|pos| !dividers.iter().any(|d| d.handle.contains(*pos)))
            .and_then(|pos| panes::topmost_at(&self.views.panes, pos));
        let mut outcomes = Vec::new();
        for (group, rect) in self.views.dock.layout(area) {
            if let Some(outcome) =
                self.group_window(ui, area, group, rect, active, (zoom_in, zoom_out))
            {
                outcomes.push(outcome);
            }
        }
        // The dividers between groups resize them. They are interacted after the groups so
        // the pane under the handle's overlap cannot take the drag first.
        for divider in dividers {
            let response = ui.interact(
                divider.handle,
                egui::Id::unique(("dock-divider", divider.path.clone())),
                egui::Sense::drag(),
            );
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(if divider.across {
                    egui::CursorIcon::ResizeHorizontal
                } else {
                    egui::CursorIcon::ResizeVertical
                });
            }
            if response.dragged_by(egui::PointerButton::Primary)
                && let Some(pos) = response.interact_pointer_pos()
            {
                self.views
                    .dock
                    .drag_divider(&divider.path, divider.room, divider.across, pos);
            }
        }
        // 1. Tab changes.
        let mut draws = Vec::new();
        let mut title_clicked = None;
        let mut toggle_max = false;
        let mut focus = None;
        for outcome in outcomes {
            if let Some(key) = outcome.close {
                self.close_pane(key);
            }
            toggle_max |= outcome.toggle_max;
            focus = focus.or(outcome.focus);
            title_clicked = title_clicked.or(outcome.title_clicked);
            if let Some(draw) = outcome.draw {
                draws.push(draw);
            }
        }
        if let Some(key) = focus
            && self.views.panes.iter().any(|p| p.key == key)
        {
            self.focus_pane(key);
            self.views.dock.select(key);
        }
        if toggle_max {
            self.views.dock.toggle_maximize();
        }
        self.work_area_drops(ui, area);
        // 2. Focus on the press; the click its release makes is remembered until then.
        if let Some(key) = pressed
            && Some(key) != active
            && self.views.panes.iter().any(|p| p.key == key)
        {
            self.focus_pane(key);
            self.views.focus_press = Some(key);
        }
        let now = self.views.active_pane().map(|p| p.key);
        // A click on the active pane's title shows its view in the panel, unless a new view's
        // form is open there.
        if title_clicked.is_some()
            && title_clicked == now
            && matches!(
                self.bench,
                workbench::Bench::Select | workbench::Bench::View
            )
            && !(self.bench == workbench::Bench::View
                && self.views.subject == crate::views::Subject::NewView)
        {
            self.show_view_properties();
        }
        // 3. The active pane's input.
        if let Some(draw) = draws.iter().find(|d| Some(d.key) == now) {
            self.pane_input(ui, draw);
        }
        // 4. The focusing press ends with its release.
        if ui.input(|i| i.pointer.primary_released()) {
            self.views.focus_press = None;
        }
    }

    /// The empty work area: a hint and the button that opens the default view.
    fn empty_work_area(&mut self, ui: &mut egui::Ui, area: egui::Rect) {
        let palette = theme::Palette::current(ui);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(area)
                .id_salt("work-area-empty")
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        child.add_space((area.height() / 2.0 - 32.0).max(0.0));
        child.label(egui::RichText::new("No view is open.").color(palette.muted));
        child.add_space(8.0);
        if theme::button(&mut child, theme::Kind::Primary, "Open default view", true).clicked() {
            self.open_pane(None);
        }
    }

    /// Drops on the work area: a dragged view tab moves into a group or beside it, and a view
    /// dragged from the project browser opens there. While something is dragged over the work
    /// area the place it would go is shaded.
    fn work_area_drops(&mut self, ui: &mut egui::Ui, area: egui::Rect) {
        let ctx = ui.ctx().clone();
        let tab = egui::DragAndDrop::payload::<TabDrag>(&ctx).map(|t| t.0);
        let view = egui::DragAndDrop::payload::<Uuid7>(&ctx).map(|v| *v);
        if tab.is_none() && view.is_none() {
            return;
        }
        let Some(pos) = ctx.pointer_latest_pos().filter(|p| area.contains(*p)) else {
            return;
        };
        let target = if self.views.panes.is_empty() {
            None
        } else {
            self.views.dock.drop_at(area, pos)
        };
        let palette = theme::Palette::current(ui);
        let preview = target.map_or(area, |(_, rect)| rect);
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("dock-drop"),
        ));
        painter.rect_filled(preview.shrink(2.0), 4, palette.link.gamma_multiply(0.18));
        painter.rect_stroke(
            preview.shrink(2.0),
            4,
            Stroke::new(2.0, palette.link),
            StrokeKind::Inside,
        );
        if !ctx.input(|i| i.pointer.any_released()) {
            return;
        }
        if let Some(key) = tab {
            egui::DragAndDrop::clear_payload(&ctx);
            if let Some((drop, _)) = target {
                self.views.dock.insert(key, drop);
                self.focus_pane(key);
                self.views.dock.select(key);
                self.apply_layout(area);
            }
        } else if let Some(id) = view {
            egui::DragAndDrop::clear_payload(&ctx);
            self.open_view_at(id, target.map(|(drop, _)| drop));
            self.apply_layout(area);
        }
    }

    /// Opens view `id` where `drop` says: its open tab moves there, otherwise a new tab opens
    /// there (`None`: in the active group).
    pub(crate) fn open_view_at(&mut self, id: Uuid7, drop: Option<crate::dock::Drop>) {
        let existing = self
            .views
            .panes
            .iter()
            .rev()
            .find(|p| p.view == Some(id))
            .map(|p| p.key);
        let key = match existing {
            Some(key) => Some(key),
            None => {
                let before = self.views.panes.len();
                self.open_pane(Some(id));
                (self.views.panes.len() > before)
                    .then(|| self.views.panes.last().map(|p| p.key))
                    .flatten()
            }
        };
        let Some(key) = key else {
            return;
        };
        if let Some(drop) = drop {
            self.views.dock.insert(key, drop);
        }
        self.focus_pane(key);
        self.views.dock.select(key);
    }

    /// One tab group: its strip of tabs (click to show, drag to move, × or a middle click to
    /// close, double-click to maximize) and the image of the tab it shows. `None` when the group
    /// is gone.
    fn group_window(
        &mut self,
        ui: &mut egui::Ui,
        area: egui::Rect,
        group: u64,
        rect: egui::Rect,
        active: Option<u64>,
        zoom: (bool, bool),
    ) -> Option<GroupOutcome> {
        let (tabs, current) = self
            .views
            .dock
            .group(group)
            .map(|g| (g.tabs.clone(), g.current))?;
        let chrome = panes::chrome(rect);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .id_salt(("tab-group", group)),
        );
        child.set_clip_rect(rect.intersect(area).intersect(ui.clip_rect()));
        let palette = theme::Palette::current(ui);
        let holds_active = active.is_some_and(|a| tabs.contains(&a));
        let painter = child.painter().clone();
        painter.rect_filled(chrome.title, 0, palette.head);
        let mut out = GroupOutcome {
            draw: None,
            close: None,
            focus: None,
            toggle_max: false,
            title_clicked: None,
        };
        // The image first, so the tabs win where they meet it.
        if let Some(key) = current {
            let body = child.interact(
                chrome.body,
                egui::Id::unique(("pane-body", key)),
                viewport_sense(),
            );
            let keys = (Some(key) == active).then_some(zoom);
            out.draw = self.draw_pane(&mut child, key, chrome.body, body, keys);
        }
        let mut x = chrome.title.min.x + 2.0;
        for key in &tabs {
            let Some(title) = self
                .views
                .panes
                .iter()
                .find(|p| p.key == *key)
                .map(|p| p.title.clone())
            else {
                continue;
            };
            let width = tab_width(&child, &title);
            let tab = egui::Rect::from_min_size(
                pos2(x, chrome.title.min.y + 2.0),
                vec2(width, chrome.title.height() - 2.0),
            );
            x += width + 2.0;
            // The close glyph sits where the platform's tabs keep it: first on macOS, last
            // elsewhere.
            let close_x = if theme::TAB_CLOSE_LEADING {
                tab.min.x + 12.0
            } else {
                tab.max.x - 12.0
            };
            let close_rect =
                egui::Rect::from_center_size(pos2(close_x, tab.center().y), vec2(16.0, 16.0));
            let response = child.interact(
                tab,
                egui::Id::unique(("view-tab", *key)),
                egui::Sense::click_and_drag(),
            );
            let close = child.interact(
                close_rect,
                egui::Id::unique(("view-tab-close", *key)),
                egui::Sense::click(),
            );
            response.dnd_set_drag_payload(TabDrag(*key));
            self.views.tabs_drawn.push((*key, tab, close_rect));
            let shown = current == Some(*key);
            let fill = if shown && holds_active {
                palette.select
            } else if shown {
                palette.surface
            } else if response.hovered() {
                palette.rule
            } else {
                palette.head
            };
            painter.rect_filled(
                tab,
                CornerRadius {
                    nw: 4,
                    ne: 4,
                    sw: 0,
                    se: 0,
                },
                fill,
            );
            if shown {
                let accent = if holds_active {
                    palette.link
                } else {
                    palette.muted
                };
                painter.line_segment(
                    [
                        tab.left_top() + vec2(3.0, 0.5),
                        tab.right_top() + vec2(-3.0, 0.5),
                    ],
                    Stroke::new(2.0, accent),
                );
            }
            let (text_rect, text_inset) = if theme::TAB_CLOSE_LEADING {
                (
                    egui::Rect::from_min_max(pos2(close_rect.max.x + 2.0, tab.min.y), tab.max),
                    24.0,
                )
            } else {
                (
                    egui::Rect::from_min_max(tab.min, pos2(close_rect.min.x - 2.0, tab.max.y)),
                    8.0,
                )
            };
            let text = painter.with_clip_rect(text_rect.intersect(painter.clip_rect()));
            text.text(
                tab.left_center() + vec2(text_inset, 0.0),
                egui::Align2::LEFT_CENTER,
                &title,
                egui::FontId::proportional(12.0),
                if shown { palette.text } else { palette.muted },
            );
            if close.hovered() {
                painter.rect_filled(close_rect, 3, palette.rule);
            }
            // macOS tabs show their close glyph only under the pointer; elsewhere it stays.
            let glyph = !theme::TAB_CLOSE_LEADING || response.hovered() || close.hovered();
            if glyph {
                let line = Stroke::new(1.0, palette.text);
                let c = close_rect.center();
                painter.line_segment([c + vec2(-3.5, -3.5), c + vec2(3.5, 3.5)], line);
                painter.line_segment([c + vec2(-3.5, 3.5), c + vec2(3.5, -3.5)], line);
            }
            if close.clicked() || response.middle_clicked() {
                out.close = Some(*key);
            } else if response.double_clicked() {
                out.toggle_max = true;
            } else if response.clicked() {
                if Some(*key) == active {
                    out.title_clicked = Some(*key);
                }
                out.focus = Some(*key);
            }
            response.on_hover_text(&title);
        }
        let stroke = if holds_active {
            Stroke::new(2.0, palette.link)
        } else {
            Stroke::new(1.0, palette.rule)
        };
        // The frame marks the view itself: it runs round the image, under the tab strip, so
        // the tabs sit above the view as a CAD window's do.
        painter.rect_stroke(chrome.body, 0, stroke, StrokeKind::Inside);
        Some(out)
    }

    /// Draws pane `key` over `body` (points): resizes its target, navigates its camera from
    /// `response` (the zoom keys only when `keys` is given), renders with its mode, the view's
    /// tint and clip and the scene's hidden kinds, then paints the grid guides, annotations and
    /// selection edges. `None` when the pane is gone or its camera makes no view (the error goes
    /// to `self.error`).
    pub(super) fn draw_pane(
        &mut self,
        ui: &mut egui::Ui,
        key: u64,
        body: egui::Rect,
        response: egui::Response,
        keys: Option<(bool, bool)>,
    ) -> Option<PaneDraw> {
        // Everything read from the views is taken before the pane is borrowed mutably.
        let shown = self
            .views
            .panes
            .iter()
            .find(|p| p.key == key)?
            .view
            .and_then(|id| self.views.book.get(&id));
        // The model view tints the model (V12); the free 3D view does not.
        let tint = crate::views::tint_of(shown);
        // The view adds its depth slab and work area to the display cut (V12).
        let cut = crate::views::display_clip(self.cut.as_ref(), shown);
        // The loaded scene follows the active pane's hidden kinds and representation; another pane
        // whose view differs draws its own filtered upload.
        let hidden = shown.map_or(beamcraft_engine::KindFilter::SHOW_ALL, |v| v.hidden_kinds);
        let representation =
            shown.map_or(beamcraft_engine::Representation::Full, |v| v.representation);
        // A view with filter overrides draws its own scene with their colours and hidden elements.
        let view_overlay = shown
            .and_then(|v| self.views.overlays.get(&v.id))
            .map(|o| (o.key, std::sync::Arc::clone(&o.overlay)));
        let overlay_key = view_overlay.as_ref().map_or(0, |(k, _)| *k);
        let own_scene = hidden != self.views.shown
            || representation != self.views.shown_representation
            || view_overlay.is_some();
        let scale = ui.ctx().pixels_per_point();
        let [width, height] = target_size([body.width(), body.height()], scale);
        let dark = ui.ctx().theme() == egui::Theme::Dark;
        let pane = self.views.panes.iter_mut().find(|p| p.key == key)?;
        let selected_only = pane.mode == RenderMode::SelectedOnly;
        pane.body = body;
        if pane.target.size() != Some([width, height]) {
            let started = Instant::now();
            // Only the targets follow the size; the shader and the pipeline stay.
            match pane
                .target
                .resize(&self.state, width, height, self.source.samples, &self.stats)
            {
                Ok(_) => self.stats.resize_ns.add_duration(started.elapsed()),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        if let Some(texture) = pane.target.texture() {
            ui.painter().image(
                texture,
                body,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        let hovered = response.hovered();
        let (delta, shift, ctrl, scroll_y, pinch) = ui.input(|i| {
            (
                i.pointer.delta(),
                i.modifiers.shift,
                i.modifiers.ctrl,
                if hovered {
                    i.smooth_scroll_delta.y
                } else {
                    0.0
                },
                if hovered { i.zoom_delta() } else { 1.0 },
            )
        });
        let (zoom_in, zoom_out) = keys.unwrap_or((false, false));
        let primary = response.dragged_by(egui::PointerButton::Primary);
        let secondary = response.dragged_by(egui::PointerButton::Secondary);
        let middle = response.dragged_by(egui::PointerButton::Middle);
        let (orbit, pan, zoom) = navigation(
            self.preset,
            delta,
            primary,
            secondary,
            middle,
            ctrl,
            shift,
            pane.camera.distance(),
            body.height(),
            hovered,
            scroll_y,
            pinch,
            zoom_in,
            zoom_out,
            self.invert_zoom,
        );
        // Tekla's keyboard rotation, in the active pane only: Ctrl+arrows turn the view 15
        // degrees, Shift+arrows 5, about the same rotation point the mouse uses.
        let orbit = if keys.is_some() && !ui.ctx().egui_wants_keyboard_input() {
            let step = arrow_orbit(ui);
            [orbit[0] + step[0], orbit[1] + step[1]]
        } else {
            orbit
        };
        // A contour grip holding the pointer takes the primary drag from the camera (V18): a
        // trackpad's primary drag would otherwise orbit while the grip is being dragged.
        let grip_holds_pointer = self.contour.holds_pointer()
            || self.member_grips.holds_pointer()
            || self.point_selection.holds_pointer()
            || self.bolt.holds_pointer();
        let (orbit, pan) = if grip_holds_pointer {
            ([0.0; 2], [0.0; 2])
        } else {
            (orbit, pan)
        };
        // F8 locks rotation; pan and zoom still work. The lock is shown on the view while it
        // holds, and a turn it stops says why, so a locked view never just seems broken.
        let orbit = if self.rotation_locked {
            if orbit != [0.0; 2] {
                self.edit_note = Some(Ok("Rotation locked — press F8 to unlock.".into()));
            }
            let palette = crate::theme::Palette::current(ui);
            let text = ui.painter().layout_no_wrap(
                "Rotation locked · F8".into(),
                egui::FontId::proportional(11.0),
                palette.text,
            );
            let badge = egui::Rect::from_min_size(
                body.left_top() + vec2(8.0, 8.0),
                text.size() + vec2(12.0, 6.0),
            );
            ui.painter().rect_filled(badge, 3, palette.head);
            ui.painter().rect_stroke(
                badge,
                3,
                Stroke::new(1.0, palette.rule),
                egui::StrokeKind::Inside,
            );
            ui.painter()
                .galley(badge.min + vec2(6.0, 3.0), text, palette.text);
            [0.0; 2]
        } else {
            orbit
        };
        let aspect = pane.target.aspect();
        // Zoom toward the cursor: keep the point under the pointer still while zooming. A
        // hostile cursor or an extreme distance falls back to the view centre.
        let pan = if zoom == 0.0 {
            pan
        } else {
            // hover_pos (not interact_pointer_pos): egui fills the latter only while a
            // button is down on this widget, so wheel and pinch zoom need the hover point.
            let ndc = response.hover_pos().and_then(|pos| {
                ndc_of(
                    [pos.x, pos.y],
                    [response.rect.min.x, response.rect.min.y],
                    [response.rect.width(), response.rect.height()],
                )
            });
            match ndc.map(|n| pane.camera.cursor_zoom_pan(n, aspect, zoom)) {
                Some(Ok(extra)) => [pan[0] + extra[0], pan[1] + extra[1]],
                _ => pan,
            }
        };
        // The rotation point (Tekla's): the selected element's centre while one is selected,
        // else the point the user set, else the camera's own target. The orbit turns rigidly
        // about it; pan and zoom stay as they are.
        let display_origin = self
            .loaded
            .as_ref()
            .map_or([0.0; 3], |l| l.summary.origin_mm);
        let selected_centre = self
            .editor
            .selected()
            .zip(self.loaded.as_ref())
            .and_then(|(selected, l)| element_centre(&l.snapshot, &selected.id));
        let pivot = selected_centre.or(pane.pivot);
        let scene_pivot = pivot.map(|p| {
            std::array::from_fn::<f32, 3, _>(|i| {
                (p.get(i).copied().unwrap_or(0.0) - display_origin.get(i).copied().unwrap_or(0.0))
                    as f32
            })
        });
        let moved = match scene_pivot {
            Some(p) if orbit != [0.0; 2] => pane
                .camera
                .orbit_about(p, orbit)
                .and_then(|()| pane.camera.navigate([0.0; 2], pan, zoom)),
            _ => pane.camera.navigate(orbit, pan, zoom),
        };
        let mut view = match moved.and_then(|()| pane.camera.view(aspect)) {
            Ok(view) => view,
            Err(e) => {
                self.error = Some(e.to_string());
                return None;
            }
        };
        view.tint = tint;
        // Setting the rotation point: Ctrl+Shift+middle click, or V, at the model point under
        // the pointer (a face, else the ground).
        let set_pivot = hovered
            && ((ctrl && shift && response.clicked_by(egui::PointerButton::Middle))
                || (!ui.ctx().egui_wants_keyboard_input()
                    && ui.input(|i| {
                        // A layout or input method that types the letter without a key event
                        // still sets the point.
                        (i.key_pressed(egui::Key::V) && i.modifiers.is_none())
                            || i.events.iter().any(|e| {
                                matches!(e, egui::Event::Text(t) if t.eq_ignore_ascii_case("v"))
                            })
                    })));
        if set_pivot
            && let Some(pos) = response.hover_pos()
            && let Some(ndc) = ndc_of(
                [pos.x, pos.y],
                [response.rect.min.x, response.rect.min.y],
                [response.rect.width(), response.rect.height()],
            )
            && let Some(ray) = ray_through(&view, ndc, display_origin)
            && let Some(l) = self.loaded.as_ref()
        {
            let shown = pane.view.and_then(|id| self.views.book.get(&id));
            if let Some(point) = model_point(&l.snapshot, shown, self.cut.as_ref(), &ray) {
                pane.pivot = Some(point);
            }
        }
        let rotating = !pane.camera.is_aligned()
            && !grip_holds_pointer
            && !self.rotation_locked
            && (orbit != [0.0; 2]
                || self
                    .preset
                    .orbit_drag(primary, secondary, middle, ctrl, shift));
        let rotation_point = rotating.then(|| {
            pivot.unwrap_or_else(|| {
                let [x, y, z] = pane.camera.target();
                let [ox, oy, oz] = display_origin;
                [ox + f64::from(x), oy + f64::from(y), oz + f64::from(z)]
            })
        });
        // The same clear colours `screenshot-view` answers with (issue 562 item 36): the dark
        // theme sits on the renderer's dark background, the light one on the paper tone.
        let background = if dark {
            crate::render::DARK_BACKGROUND
        } else {
            crate::render::LIGHT_BACKGROUND
        };
        let grids = self
            .loaded
            .as_ref()
            .filter(|_| {
                pane.grids
                    && shown.is_none_or(|view| view.shows_kind(beamcraft_engine::ElementKind::Grid))
            })
            .map(|loaded| {
                let elevations: Vec<_> = self
                    .tools
                    .definitions
                    .levels
                    .iter()
                    .map(|level| level.elevation_mm)
                    .collect();
                self.grid_scene.display(
                    response.rect,
                    &view,
                    loaded.summary.origin_mm,
                    self.grid_edit
                        .as_ref()
                        .map_or(&[][..], |edit| edit.selected.as_slice()),
                    shown,
                    &elevations,
                )
            });
        let depth_tested_grids = pane.target.renderer().is_some()
            && matches!(pane.mode, RenderMode::Shaded | RenderMode::Grey);
        if let Some(renderer) = pane.target.renderer_mut() {
            renderer.background = background;
            if depth_tested_grids && let Some(grids) = &grids {
                let colour =
                    crate::grid::guide_colour(theme::Palette::current(ui)).to_srgba_unmultiplied();
                renderer.set_guides(
                    &self.state.device,
                    &self.state.queue,
                    grids.guides(display_origin),
                    colour,
                );
            } else {
                renderer.clear_guides();
            }
        }
        if let Some(l) = &self.loaded {
            if own_scene {
                let token = l.snapshot.token().as_str().to_owned();
                let stale = pane.filtered.as_ref().is_none_or(|(t, h, r, k, _)| {
                    *t != token || *h != hidden || *r != representation || *k != overlay_key
                });
                if stale {
                    let overlay = view_overlay
                        .as_ref()
                        .map(|(_, o)| std::sync::Arc::clone(o))
                        .or_else(|| self.colour.as_ref().map(|(_, o)| std::sync::Arc::clone(o)));
                    let overlay = crate::colour_sets::Overlay::with_faults(
                        overlay.as_deref(),
                        self.grid_scene.bolt_faults.keys().copied(),
                    );
                    let built = crate::scene::Scene::from_snapshot_showing(
                        &l.snapshot,
                        representation,
                        &l.uploaded.resident(),
                        overlay.as_deref(),
                        hidden,
                    )
                    .and_then(|scene| {
                        crate::render::Uploaded::upload(
                            &self.state.device,
                            &self.state.queue,
                            &scene,
                            Some(&l.uploaded),
                        )
                    });
                    match built {
                        Ok(uploaded) => {
                            pane.filtered =
                                Some((token, hidden, representation, overlay_key, uploaded))
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            }
            let uploaded = match &pane.filtered {
                Some((_, h, r, k, uploaded))
                    if own_scene && *h == hidden && *r == representation && *k == overlay_key =>
                {
                    uploaded
                }
                _ => &l.uploaded,
            };
            // The display cut is uniform state: the scene and its snapshot never change.
            // Planes are model millimetres; the uniform is scene-centred.
            let clip =
                crate::views::display_clip_gpu(self.cut.as_ref(), shown, l.summary.origin_mm);
            // One loaded scene, five drawing styles: the mode picks the pipeline and never
            // rewrites the snapshot or its token.
            if pane.mode == RenderMode::SelectedOnly {
                // The one engine query runs on a selection or reload change, not per frame;
                // the fields are disjoint, so the cache updates while the scene is borrowed.
                let key = (
                    self.editor
                        .selected()
                        .map(|s| s.id.clone())
                        .unwrap_or_default(),
                    l.summary.origin_mm,
                );
                if pane.selected_only.0 != key {
                    let draw = self
                        .editor
                        .selected()
                        .and_then(|s| beamcraft_engine::ElementId::parse(&s.id).ok())
                        .and_then(|id| {
                            crate::scene::SelectedDraw::of(&l.snapshot, &id, l.summary.origin_mm)
                        });
                    pane.selected_only = (key, draw);
                }
            }
            if let Some(renderer) = pane.target.renderer() {
                match pane.mode {
                    RenderMode::SelectedOnly => match &pane.selected_only.1 {
                        Some(selected) => {
                            renderer.draw_one(
                                &self.state.device,
                                &self.state.queue,
                                &l.uploaded,
                                view,
                                &self.stats,
                                &selected.digest,
                                &selected.instance,
                                &clip,
                            );
                        }
                        // Nothing selected: an empty view, not the whole model.
                        None => {
                            renderer.draw(
                                &self.state.device,
                                &self.state.queue,
                                &l.uploaded,
                                view,
                                &self.stats,
                                RenderMode::SelectedOnly,
                                &clip,
                            );
                        }
                    },
                    mode => {
                        renderer.draw(
                            &self.state.device,
                            &self.state.queue,
                            uploaded,
                            view,
                            &self.stats,
                            mode,
                            &clip,
                        );
                    }
                }
            }
        }
        let mut need_bolt_load = false;
        if let Some(l) = &self.loaded {
            // A view that hides the grid kind hides its lines and bubbles too, like it hides
            // beams (issue 569 item 13): `pane.grids` is only the pane's guides switch.
            // The New grid form shows the grid it would create before Create: the editor of
            // an existing grid has `grid_edit`, a new one does not. Lines already in the model
            // are left out, so a form matching an existing grid draws no second label.
            if self.bench == workbench::Bench::Grid && self.grid_edit.is_none() {
                crate::grid::paint_preview(
                    ui,
                    response.rect,
                    &view,
                    l.summary.origin_mm,
                    &crate::grid::new_preview_lines(
                        self.grid_form.preview_lines(),
                        &self.grid_scene.lines,
                    ),
                );
            }
            if let Some(grids) = &grids {
                let bubbles = self.grid_scene.paint(
                    ui,
                    response.rect,
                    &view,
                    l.summary.origin_mm,
                    grids,
                    depth_tested_grids,
                );
                crate::levels::paint_sections(
                    ui,
                    response.rect,
                    &view,
                    l.summary.origin_mm[2],
                    self.grid_scene.bounds(&l.summary),
                    &self.tools.definitions.levels,
                    crate::levels::SectionMarks {
                        selected: Some(self.level_panel.selected_ids()),
                        avoid: &bubbles,
                    },
                );
            }
            if let Ok(rows) = self.annotation.rows.as_deref()
                && !rows.is_empty()
            {
                // V16 SelectedOnly draws the selected element only: annotations of hidden
                // elements hide with their hosts, and nothing is selected draws none (issue 569
                // item 18). Every other mode keeps all rows.
                let selected = (pane.mode == RenderMode::SelectedOnly)
                    .then(|| self.editor.selected().map(|s| s.id.clone()));
                let all_rows = |_: &annotation_panel::Row| true;
                let nothing_selected = |_: &annotation_panel::Row| false;
                let selected_rows = |row: &annotation_panel::Row| {
                    selected
                        .as_ref()
                        .and_then(|s| s.as_ref())
                        .is_some_and(|id| row.hosts.iter().any(|h| h == id))
                };
                let keep: &dyn Fn(&annotation_panel::Row) -> bool = match &selected {
                    None => &all_rows,
                    Some(None) => &nothing_selected,
                    Some(Some(_)) => &selected_rows,
                };
                annotation_panel::paint(ui, response.rect, &view, l.summary.origin_mm, rows, keep);
            }
            // The rest of an area selection, outlined like the primary element.
            let ids = self.selection_ids();
            if ids.len() > 1 {
                let key = format!("{}|{}", ids.join(","), l.snapshot.token().as_str());
                if self.many_edges.0 != key {
                    let edges = ids
                        .iter()
                        .flat_map(|id| selection_edges(&l.snapshot, id))
                        .collect();
                    self.many_edges = (key, edges);
                }
                draw_selection(
                    &ui.painter_at(response.rect),
                    response.rect,
                    &view,
                    l.summary.origin_mm,
                    &self.many_edges.1,
                    cut.as_ref(),
                );
            }
            if let Some(selected) = self.editor.selected() {
                let key = (selected.id.clone(), l.snapshot.token().as_str().to_owned());
                if self.selection_edges.0 != key {
                    let edges = selection_edges(&l.snapshot, &selected.id);
                    self.selection_edges = (key, edges);
                }
                let painter = ui.painter_at(response.rect);
                draw_selection(
                    &painter,
                    response.rect,
                    &view,
                    l.summary.origin_mm,
                    &self.selection_edges.1,
                    cut.as_ref(),
                );
                if hidden.is_visible(beamcraft_engine::ElementKind::Connection) {
                    let bolt_ids = if selected_only {
                        std::slice::from_ref(&selected.id)
                    } else {
                        ids.as_slice()
                    };
                    if !self.bolt.has_revision(&l.snapshot)
                        && bolt_ids.iter().any(|id| {
                            beamcraft_model::id::ElementId::parse(id)
                                .ok()
                                .is_some_and(|wanted| {
                                    self.bolt.groups.iter().any(|g| g.id == wanted)
                                        || l.snapshot.element(&wanted).is_some_and(|entry| {
                                            entry.kind == beamcraft_engine::ElementKind::Connection
                                        })
                                })
                        })
                    {
                        need_bolt_load = true;
                    }
                    let planes = cut
                        .as_ref()
                        .and_then(|clip| clip.effective().ok())
                        .unwrap_or_default();
                    let live_edit =
                        self.previewing_selected_bolt()
                            .map(str::to_owned)
                            .and_then(|id| {
                                let wanted = beamcraft_model::id::ElementId::parse(&id).ok()?;
                                view_overlay
                                    .as_ref()
                                    .is_none_or(|(_, overlay)| !overlay.hides(wanted))
                                    .then(|| self.bolt_draft().map(|draft| (wanted, draft)))
                                    .flatten()
                            });
                    let suppressed = live_edit.as_ref().map(|(id, _)| *id);
                    let centres = self.bolt.selected_centres(bolt_ids, &l.snapshot);
                    if !centres.is_empty() {
                        let palette = theme::Palette::current(ui);
                        let color = palette.link;
                        for group in centres {
                            if Some(group.id) != suppressed
                                && view_overlay
                                    .as_ref()
                                    .is_none_or(|(_, overlay)| !overlay.hides(group.id))
                            {
                                super::bolt_panel::paint_bolt_centres(
                                    &painter,
                                    response.rect,
                                    &view,
                                    l.summary.origin_mm,
                                    &group.bearings_mm,
                                    &planes,
                                    color,
                                );
                                super::bolt_panel::paint_bolt_endpoints(
                                    &painter,
                                    response.rect,
                                    &view,
                                    l.summary.origin_mm,
                                    group.point1_mm,
                                    group.point2_mm,
                                    &planes,
                                    palette,
                                );
                            }
                        }
                    }
                    if let Some((_, draft)) = &live_edit {
                        super::bolt_panel::paint_bolt_draft_clipped(
                            ui,
                            response.rect,
                            &view,
                            l.summary.origin_mm,
                            draft,
                            &planes,
                        );
                        if let Some(drag) = self.bolt.grip_drag
                            && let Some(snap) = drag.snap
                            && let Some(at) = crate::grid::project(
                                drag.to,
                                response.rect,
                                &view,
                                l.summary.origin_mm,
                            )
                        {
                            super::creation_panel::paint_snap_marker(
                                &painter,
                                at,
                                snap,
                                theme::BRAND_LIGHT,
                            );
                        }
                    }
                }
                // The selected plate's contour grips (V18): dormant while a creation tool or a
                // view pick owns the pointer, on any bench other than Select, whose click
                // pickers (weld pairs, annotations) would lose their clicks to a grip, and while
                // the selection's reading is stale — a grip off the moved plate floats (issue
                // 569 item 12).
                if ids.len() > 1 || self.has_selected_points() {
                    self.paint_selected_part_points(
                        &painter,
                        response.rect,
                        &view,
                        l.summary.origin_mm,
                    );
                } else if let Some(contour) = selected.contour.as_ref()
                    && !self.contour_grips_dormant()
                {
                    contour_grips::paint(
                        &painter,
                        response.rect,
                        &view,
                        l.summary.origin_mm,
                        contour,
                        &self.contour,
                    );
                } else {
                    self.paint_member_grips(&painter, response.rect, &view, l.summary.origin_mm);
                }
            } else {
                self.selection_edges = Default::default();
            }
            if hidden.is_visible(beamcraft_engine::ElementKind::Connection) {
                let planes = cut
                    .as_ref()
                    .and_then(|clip| clip.effective().ok())
                    .unwrap_or_default();
                let painter = ui.painter_at(response.rect);
                let palette = crate::theme::Palette::current(ui);
                self.paint_hole_only_groups(
                    &painter,
                    response.rect,
                    &view,
                    l.summary.origin_mm,
                    &ids,
                    &planes,
                    palette,
                );
            }
            {
                let planes = cut
                    .as_ref()
                    .and_then(|clip| clip.effective().ok())
                    .unwrap_or_default();
                let painter = ui.painter_at(response.rect);
                let palette = crate::theme::Palette::current(ui);
                self.paint_record_marks(
                    &painter,
                    response.rect,
                    &view,
                    l.summary.origin_mm,
                    &planes,
                    palette,
                );
                self.paint_cut_grip(&painter, response.rect, &view, palette);
                if self.views.active_pane().map(|p| p.key) == Some(key) {
                    self.paint_cycle(ui, response.rect, &view, cut.as_ref());
                }
            }
            // Draw the assembly MAIN badge last (after all selection edges and grips) offset
            // cleanly with a leader line so wireframe lines never cross through the label.
            if ids.len() > 1
                && let Some(selected) = self.editor.selected()
                && let Some(asm) = self.assembly_for_part(&selected.id)
                && let Some(main_id) = asm.main.as_deref()
                && let Some(centre) = element_centre(&l.snapshot, main_id)
                && let Some(at) =
                    crate::grid::project(centre, response.rect, &view, l.summary.origin_mm)
            {
                let painter = ui.painter_at(response.rect);
                let palette = crate::theme::Palette::current(ui);
                let galley = painter.layout_no_wrap(
                    format!("MAIN · {}", asm.name),
                    egui::FontId::proportional(10.5),
                    palette.text,
                );
                let size = galley.size() + vec2(10.0, 5.0);
                let safe = response.rect.shrink2(size * 0.5 + vec2(6.0, 6.0));
                let badge_center = if safe.is_positive() {
                    (at + vec2(44.0, -26.0)).clamp(safe.min, safe.max)
                } else {
                    at + vec2(44.0, -26.0)
                };
                let badge = egui::Rect::from_center_size(badge_center, size);
                painter.circle_filled(at, 3.0, theme::BRAND);
                painter.line_segment([at, badge.left_center()], Stroke::new(1.2, theme::BRAND));
                painter.rect_filled(badge, 3, palette.head);
                painter.rect_stroke(badge, 3, Stroke::new(1.5, theme::BRAND), StrokeKind::Inside);
                painter.galley(badge.min + vec2(5.0, 2.5), galley, palette.text);
            }
        }
        if need_bolt_load {
            self.bolt_load();
        }
        if let Some(point) = rotation_point {
            paint_pivot(ui, response.rect, &view, display_origin, point);
        }
        Some(PaneDraw {
            key,
            response,
            view,
        })
    }

    /// The active pane's click, hover previews and tool dispatch: a click selects, picks a grid
    /// line or a view point, or places a point of the armed tool. A pane that is not the active
    /// one takes none of them, and the click that focused the pane only focuses it unless it may
    /// select (`focus_click_selects`).
    pub(super) fn pane_input(&mut self, ui: &mut egui::Ui, draw: &PaneDraw) {
        if self.views.active_pane().map(|p| p.key) != Some(draw.key) {
            return;
        }
        let swallow = self.views.focus_press == Some(draw.key) && !self.focus_click_selects();
        let response = &draw.response;
        let view = &draw.view;
        let ctrl = ui.input(|input| input.modifiers.ctrl);
        let mut picked = None;
        // The contour grips (V18) see the pointer before any click: a grip drag is not a
        // selection or a camera move, and its release commits one contour edit.
        let point_hold = !swallow && self.point_selection_input(ui, response, view);
        if !point_hold
            && !swallow
            && self.two_point.is_none()
            && response.clicked_by(egui::PointerButton::Primary)
        {
            self.clear_point_selection();
        }
        let grip_hold = point_hold
            || (!swallow
                && (self.cut_grip_input(ui, response, view)
                    | self.member_grip_input(ui, response, view)
                    | self.contour_input(ui, response, view)
                    | self.bolt_grip_input(ui, response, view)));
        // Tab steps through the snap candidates under a resting pointer while a point is being
        // placed; moving the pointer returns to the strongest one.
        if response.hovered() {
            let placing = self.plate_mode || self.beam_mode || self.picking_point();
            if ui.input(|i| i.pointer.delta().length() > 2.0) {
                self.snap_cycle = 0;
            }
            if placing && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
                self.snap_cycle = self.snap_cycle.wrapping_add(1);
            }
            // Off a placement, Tab steps through what a click would select (Apibim-com/BeamCraft#851).
            let pointer = response.hover_pos();
            self.drop_moved_cycle(pointer);
            if !placing
                && self.tab_offers()
                && let Some(pos) = pointer
                && let Some(back) = ui.input_mut(|i| {
                    if i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab) {
                        Some(true)
                    } else {
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
                            .then_some(false)
                    }
                })
                && let Some(ndc) = ndc_of(
                    [pos.x, pos.y],
                    [response.rect.min.x, response.rect.min.y],
                    [response.rect.width(), response.rect.height()],
                )
                && let Some(ray) = ray_through(view, ndc, self.view_origin())
            {
                self.cycle_pick(pos, ray, back);
                // The same key moves the keyboard focus into a field of a panel, and typing and
                // shortcuts would go there.
                ui.memory_mut(|memory| {
                    memory.move_focus(egui::FocusDirection::None);
                    if let Some(focused) = memory.focused() {
                        memory.surrender_focus(focused);
                    }
                });
            }
        }
        let finished_creation = !grip_hold && self.finish_creation_gesture(response, view);
        // A closure gesture consumes the click before it can append another point.
        if !swallow
            && !grip_hold
            && !finished_creation
            && response.clicked_by(egui::PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(ndc) = ndc_of(
                [pos.x, pos.y],
                [response.rect.min.x, response.rect.min.y],
                [response.rect.width(), response.rect.height()],
            )
            && let Some(ray) = ray_through(
                view,
                ndc,
                self.loaded
                    .as_ref()
                    .map_or([0.0; 3], |l| l.summary.origin_mm),
            )
        {
            picked = Some((pos, ray));
        }
        // Area selection (Tekla): a left drag on the Select bench draws a rectangle. Left to
        // right takes what lies wholly inside, right to left what it touches. Ctrl adds, Shift
        // toggles, no modifier replaces. Only the mouse preset: on a trackpad a left drag orbits.
        // The line tools pick their parts with the same rectangle.
        let fit_parts = self.fit_picking_parts();
        if !swallow
            && !grip_hold
            && self.preset == super::Preset::Mouse
            && (self.focus_click_selects() || fit_parts)
        {
            if response.drag_started_by(egui::PointerButton::Primary) {
                self.area_start = response.interact_pointer_pos();
            }
            if let Some(start) = self.area_start {
                // The raw pointer, not the pane response: the release may land outside it.
                let (now, down, released, ctrl, shift) = ui.input(|i| {
                    (
                        i.pointer.latest_pos(),
                        i.pointer.primary_down(),
                        i.pointer.primary_released(),
                        i.modifiers.ctrl,
                        i.modifiers.shift,
                    )
                });
                let now = now.unwrap_or(start);
                let area = egui::Rect::from_two_pos(start, now);
                let crossing = now.x < start.x;
                if released || !down {
                    self.area_start = None;
                    if area.width() > 3.0 && area.height() > 3.0 {
                        if fit_parts {
                            let hits = self.loaded.as_ref().map_or_else(Vec::new, |loaded| {
                                let shown = self.views.active_view();
                                area_hits(
                                    &loaded.snapshot,
                                    response.rect,
                                    view,
                                    loaded.summary.origin_mm,
                                    area,
                                    crossing,
                                    |kind| {
                                        *kind != beamcraft_engine::ElementKind::Grid
                                            && shown.is_none_or(|v| v.shows_kind(*kind))
                                    },
                                )
                            });
                            self.fit_area_pick(hits, shift);
                        } else {
                            self.area_select(area, response.rect, view, crossing, ctrl, shift);
                        }
                    }
                } else {
                    paint_area(ui, response.rect, area, crossing);
                }
            }
        } else {
            self.area_start = None;
        }
        if self.plate_mode {
            let resolved = response
                .hover_pos()
                .and_then(|pos| {
                    ndc_of(
                        [pos.x, pos.y],
                        [response.rect.min.x, response.rect.min.y],
                        [response.rect.width(), response.rect.height()],
                    )
                })
                .and_then(|ndc| {
                    ray_through(
                        view,
                        ndc,
                        self.loaded
                            .as_ref()
                            .map_or([0.0; 3], |l| l.summary.origin_mm),
                    )
                })
                .and_then(|ray| self.creation_hit(ray, true).ok());
            self.plate_hover = resolved.map(|(point, _)| point);
            self.snap_hover = resolved.and_then(|(_, kind)| kind);
            self.paint_plate_draft(ui, response.rect, view);
        }
        // The ghost preview follows the pointer on the plane through the armed start, parallel
        // to the view; the committed endpoint comes from the click.
        if self.beam_mode {
            match response.hover_pos().and_then(|pos| {
                ndc_of(
                    [pos.x, pos.y],
                    [response.rect.min.x, response.rect.min.y],
                    [response.rect.width(), response.rect.height()],
                )
            }) {
                Some(ndc) => {
                    self.update_ghost(view, ndc);
                    self.paint_member_draft(ui, response.rect, view);
                }
                None => {
                    self.member_cursor = None;
                    self.snap_hover = None;
                }
            }
        }
        if self.bench == workbench::Bench::Bolt && !self.bolt.parts.is_empty() {
            self.paint_bolt_parts(ui, response.rect, view);
        }
        if self.bench == workbench::Bench::Weld {
            self.paint_weld_parts(ui, response.rect, view);
        }
        if matches!(
            self.bench,
            workbench::Bench::Fit | workbench::Bench::Cut | workbench::Bench::Hole
        ) {
            self.paint_fit_parts(ui, response.rect, view);
        }
        // The Bolt bench previews the row and the holes the form would commit: the engine
        // decides over the snapshot, the paint projects (V19 slice 3). Display only.
        if self.bench == workbench::Bench::Bolt
            && let Some(loaded) = self.loaded.as_ref()
            && let Some(draft) = self.bolt_draft()
        {
            super::bolt_panel::paint_bolt_draft(
                ui,
                response.rect,
                view,
                loaded.summary.origin_mm,
                &draft,
            );
        }
        // An end chamfer shows its cut face before the click.
        if self.detail_active(super::fit_panel::Detail::ChamferEnd)
            && !self.fit.busy()
            && let Some(origin) = self.loaded.as_ref().map(|l| l.summary.origin_mm)
            && let Some(pos) = response.hover_pos()
            && let Some(ndc) = ndc_of(
                [pos.x, pos.y],
                [response.rect.min.x, response.rect.min.y],
                [response.rect.width(), response.rect.height()],
            )
            && let Some(ray) = ray_through(view, ndc, origin)
            && let Ok(Some((id, _))) = self.part_under(ray)
            && let Ok(chamfer) = self.chamfer_at(&id, ray)
        {
            let corners: Option<Vec<_>> = chamfer
                .face
                .iter()
                .map(|p| crate::grid::project(*p, response.rect, view, origin))
                .collect();
            if let Some(corners) = corners {
                let red = egui::Color32::from_rgb(230, 70, 70);
                let fill = egui::Color32::from_rgba_unmultiplied(230, 70, 70, 90);
                let face = egui::Shape::convex_polygon(corners, fill, Stroke::new(2.0, red));
                ui.painter_at(response.rect).add(face);
            }
        }
        super::axes_mark::paint(
            &ui.painter_at(response.rect),
            response.rect,
            view,
            self.work_axes(),
        );
        // Copy, move, bolt, hole, cut-plane and leader points snap with the same engine snap
        // pipeline as creation and show the snapped marker and live distance.
        if self.picking_point()
            && let Some(origin_mm) = self.loaded.as_ref().map(|l| l.summary.origin_mm)
        {
            self.paint_distance_entry(ui, response.rect);
            let hover_ray = response.hover_pos().and_then(|pos| {
                ndc_of(
                    [pos.x, pos.y],
                    [response.rect.min.x, response.rect.min.y],
                    [response.rect.width(), response.rect.height()],
                )
                .and_then(|ndc| ray_through(view, ndc, origin_mm))
            });
            let hover_hit = hover_ray.and_then(|ray| self.creation_hit(ray, false).ok());
            if let Some((point, _)) = hover_hit {
                self.member_cursor = Some(point);
            } else {
                self.member_cursor = None;
            }
            self.paint_ctrl_reference(ui, response.rect, view, hover_hit.map(|(p, _)| p));
            // The rubber band runs from the first point of a two-point pick: a copy or move,
            // or the row line of a bolt group.
            let line_tool = self.line_tool().filter(|_| self.fit.parts_done);
            let band_from = self
                .two_point
                .as_ref()
                .and_then(|t| t.from)
                .or_else(|| {
                    self.bolt_picking_point()
                        .then_some(self.bolt.point1)
                        .flatten()
                })
                .or_else(|| {
                    self.weld_picking_point()
                        .then(|| self.weld.points.last().copied())
                        .flatten()
                })
                .or_else(|| {
                    line_tool
                        .filter(|tool| self.fit.line.len() < tool.points())
                        .and_then(|_| self.fit.line.last().copied())
                });
            // The points already fixed, joined, and the plane of a plane cut once it has its
            // three: a cut then marks the side the next click removes at the pointer.
            // A plane cut shows the plane it took, or before that the plane of the face under
            // the pointer.
            let plane_shown = (line_tool == Some(super::fit_panel::LineTool::Plane))
                .then(|| match self.fit.line.first() {
                    Some(_) => self.fit_plane_typed(),
                    None => hover_ray.and_then(|ray| self.face_plane(ray)),
                })
                .flatten();
            if let Some(tool) = line_tool
                && (!self.fit.line.is_empty() || plane_shown.is_some())
            {
                let painter = ui.painter_at(response.rect);
                let red = Stroke::new(2.0, egui::Color32::from_rgb(230, 70, 70));
                let fixed: Vec<_> = self
                    .fit
                    .line
                    .iter()
                    .filter_map(|p| crate::grid::project(*p, response.rect, view, origin_mm))
                    .collect();
                for pair in fixed.windows(2) {
                    if let [pa, pb] = pair {
                        painter.line_segment([*pa, *pb], red);
                    }
                }
                for p in &fixed {
                    painter.circle_filled(*p, 3.5, red.color);
                }
                // A polygon shows the edge that will close it.
                if tool == super::fit_panel::LineTool::Polygon
                    && fixed.len() >= 2
                    && let (Some(first), Some(last)) = (fixed.first(), fixed.last())
                {
                    painter.add(egui::Shape::dashed_line(&[*last, *first], red, 6.0, 4.0));
                }
                if let Some((point, normal)) = plane_shown
                    && let Some(quad) = super::fit_panel::plane_preview(point, normal)
                {
                    let corners: Option<Vec<_>> = quad
                        .iter()
                        .map(|p| crate::grid::project(*p, response.rect, view, origin_mm))
                        .collect();
                    if let Some(corners) = corners {
                        painter.add(egui::Shape::convex_polygon(
                            corners.clone(),
                            egui::Color32::from_rgba_unmultiplied(230, 70, 70, 40),
                            Stroke::NONE,
                        ));
                        let mut ring = corners;
                        if let Some(first) = ring.first().copied() {
                            ring.push(first);
                        }
                        painter.add(egui::Shape::dashed_line(&ring, red, 6.0, 4.0));
                    }
                }
                if tool.picks_side()
                    && self.fit.line.len() >= tool.points()
                    && let Some(pos) = response.hover_pos()
                {
                    painter.text(
                        pos + vec2(14.0, -14.0),
                        egui::Align2::LEFT_BOTTOM,
                        "click: remove this side",
                        egui::FontId::proportional(11.5),
                        red.color,
                    );
                }
            }
            if self.weld_picking_point() {
                let painter = ui.painter_at(response.rect);
                let picked: Vec<_> = self
                    .weld
                    .points
                    .iter()
                    .filter_map(|p| crate::grid::project(*p, response.rect, view, origin_mm))
                    .collect();
                for p in &picked {
                    painter.circle_filled(*p, 4.0, theme::BRAND);
                }
                painter.add(egui::Shape::line(picked, Stroke::new(3.0, theme::BRAND)));
            }
            if let Some(from) = band_from
                && let Some(start) = crate::grid::project(from, response.rect, view, origin_mm)
            {
                let target_px = hover_hit
                    .and_then(|(pt, _)| crate::grid::project(pt, response.rect, view, origin_mm))
                    .or_else(|| response.hover_pos());
                let painter = ui.painter_at(response.rect);
                if self.bolt_picking_point() {
                    super::bolt_panel::paint_bolt_start_marker(&painter, start);
                    painter.text(
                        start + vec2(-11.0, -11.0),
                        egui::Align2::CENTER_CENTER,
                        "1",
                        egui::FontId::proportional(11.5),
                        theme::Palette::current(ui).link,
                    );
                } else {
                    painter.circle_filled(start, 4.0, theme::BRAND);
                }
                if let Some(end_px) = target_px
                    && !hover_hit.is_some_and(|(point, _)| {
                        self.ctrl_reference.is_none()
                            && self.paint_axis_dimension(&painter, [start, end_px], from, point)
                    })
                {
                    painter.add(egui::Shape::dashed_line(
                        &[start, end_px],
                        Stroke::new(1.5, theme::BRAND),
                        6.0,
                        4.0,
                    ));
                    if let Some((pt, _)) = hover_hit {
                        let [dx, dy, dz] = [pt[0] - from[0], pt[1] - from[1], pt[2] - from[2]];
                        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                        if dist > 1e-3 {
                            let mid = egui::pos2(
                                (start.x + end_px.x) * 0.5,
                                (start.y + end_px.y) * 0.5 - 10.0,
                            );
                            painter.text(
                                mid,
                                egui::Align2::CENTER_BOTTOM,
                                format!("{dist:.0} mm"),
                                egui::FontId::proportional(11.5),
                                theme::BRAND,
                            );
                        }
                    }
                }
            }
            if let Some((point, snap_kind)) = hover_hit
                && let Some(at) = crate::grid::project(point, response.rect, view, origin_mm)
            {
                if let Some(kind) = snap_kind {
                    super::creation_panel::paint_snap_marker(
                        &ui.painter_at(response.rect),
                        at,
                        kind,
                        theme::BRAND,
                    );
                } else {
                    let painter = ui.painter_at(response.rect);
                    let stroke = Stroke::new(1.5, theme::BRAND);
                    painter.circle_stroke(at, 5.0, stroke);
                    painter.line_segment([at - vec2(8.0, 0.0), at + vec2(8.0, 0.0)], stroke);
                    painter.line_segment([at - vec2(0.0, 8.0), at + vec2(0.0, 8.0)], stroke);
                }
            }
        }
        // A grid line being drawn shows where its next end snaps.
        if self.grid_line.click.is_some()
            && let Some(loaded) = self.loaded.as_ref()
        {
            let hover_hit = response
                .hover_pos()
                .and_then(|pos| {
                    ndc_of(
                        [pos.x, pos.y],
                        [response.rect.min.x, response.rect.min.y],
                        [response.rect.width(), response.rect.height()],
                    )
                    .and_then(|ndc| ray_through(view, ndc, loaded.summary.origin_mm))
                })
                .and_then(|ray| self.grid_line_hit(ray).ok());
            self.member_cursor = hover_hit.map(|(p, _)| p);
            self.paint_ctrl_reference(ui, response.rect, view, hover_hit.map(|(p, _)| p));
            if let Some((point, Some(kind))) = hover_hit
                && let Some(at) =
                    crate::grid::project(point, response.rect, view, loaded.summary.origin_mm)
            {
                super::creation_panel::paint_snap_marker(
                    &ui.painter_at(response.rect),
                    at,
                    kind,
                    theme::BRAND,
                );
            }
        }
        if self.views.picking.is_some() {
            let hover = response.hover_pos().and_then(|pos| {
                ndc_of(
                    [pos.x, pos.y],
                    [response.rect.min.x, response.rect.min.y],
                    [response.rect.width(), response.rect.height()],
                )
                .and_then(|ndc| ray_through(view, ndc, self.view_origin()))
            });
            self.paint_view_picking(ui, response.rect, view, hover);
        }
        if let Some((pos, ray)) = picked {
            self.offer_to_tool(pos);
            if self.views.picking.is_some() {
                self.view_click(ray);
            } else if self.two_point.is_some() {
                if ctrl {
                    self.set_ctrl_reference(ray, false);
                } else {
                    self.two_point_click(ray);
                    self.ctrl_reference = None;
                }
            } else if self.plane_pick {
                if let Some(loaded) = &self.loaded {
                    match beamcraft_engine::work_plane::pick_work_plane(
                        &loaded.snapshot,
                        ray.origin,
                        ray.direction,
                    ) {
                        Ok(Some(plane)) => {
                            self.plane_form.set(plane);
                            self.install_plane(Some(plane));
                        }
                        Ok(None) => {
                            self.tool_note = Some(Err("No face was hit; pick a model face.".into()))
                        }
                        Err(e) => self.tool_note = Some(Err(e.to_string())),
                    }
                }
            } else if self.grid_line.click.is_some() {
                if ctrl {
                    self.set_ctrl_reference(ray, false);
                } else {
                    self.place_grid_line(ray);
                    self.ctrl_reference = None;
                }
            } else if self.plate_mode {
                if ctrl {
                    self.set_ctrl_reference(ray, true);
                } else {
                    self.place_plate(ray);
                    self.ctrl_reference = None;
                }
            } else if self.beam_mode {
                if ctrl {
                    self.set_ctrl_reference(ray, false);
                } else {
                    self.place_beam(ray);
                    self.ctrl_reference = None;
                }
            } else if self.bench == workbench::Bench::Annotations {
                self.annotation_click(ray);
            } else if self.bench == workbench::Bench::Weld {
                if ctrl && self.weld_picking_point() {
                    self.set_ctrl_reference(ray, false);
                } else {
                    self.weld_click(ray);
                }
            } else if matches!(
                self.bench,
                workbench::Bench::Fit | workbench::Bench::Cut | workbench::Bench::Hole
            ) {
                self.fit_click(ray);
            } else if self.bench == workbench::Bench::Assembly {
                self.assembly_click(ray);
            } else if self.bench == workbench::Bench::Bolt {
                if ctrl && self.bolt_picking_point() {
                    self.set_ctrl_reference(ray, false);
                } else {
                    self.bolt_click(ray);
                }
            } else if self.bench == workbench::Bench::Pass {
                self.pass_click(ray);
            } else if matches!(
                self.bench,
                workbench::Bench::Select
                    | workbench::Bench::View
                    | workbench::Bench::Levels
                    | workbench::Bench::Move
                    | workbench::Bench::Copy
                    | workbench::Bench::Delete
                    | workbench::Bench::Array
                    | workbench::Bench::CutPlane
                    | workbench::Bench::Colour
                    | workbench::Bench::Numbering
                    | workbench::Bench::Reference
            ) && !self.other_command_running()
            {
                self.select_in_pane(draw, pos, ray, ctrl);
            }
            self.tool_offer = None;
        }
    }

    /// Ordinary selection is reached only when the active tool does not own the click.
    fn select_in_pane(&mut self, draw: &PaneDraw, pos: egui::Pos2, ray: Ray, ctrl: bool) {
        // What Tab offered at this spot, then a cut mark, come before the ordinary pick.
        if let Some(candidate) = self.take_cycled(pos) {
            self.select_candidate(candidate, ray, ctrl);
            return;
        }
        if let Some((part, kind, ordinal)) =
            self.hit_record_mark(draw.response.rect, &draw.view, pos)
        {
            self.select_candidate(
                beamcraft_engine::views::PickCandidate::Record {
                    part,
                    kind,
                    ordinal,
                },
                ray,
                ctrl,
            );
            return;
        }
        self.picked_record = None;
        let shown = self.views.active_view();
        if self.grids_shown()
            && shown.is_none_or(|v| v.shows_kind(beamcraft_engine::ElementKind::Grid))
        {
            // Only the pane's visible guides can be selected. Snap switches are independent.
            if (!ctrl || self.grid_edit.is_some())
                && self
                    .selection
                    .is_on(beamcraft_engine::query::pick::SelectionClass::Grids)
                && let Some(id) = self
                    .grid_scene
                    .hit_test(
                        draw.response.rect,
                        &draw.view,
                        self.view_origin(),
                        pos,
                        shown,
                    )
                    .map(|grid| grid.id.clone())
            {
                if ctrl {
                    self.toggle_selected_grid(&id);
                } else {
                    self.select_grid(&id);
                }
                return;
            }
            // A level drawn edge-on in a section is drawn with the grid guides.
            if (!ctrl || self.bench == workbench::Bench::Levels)
                && let Some(loaded) = &self.loaded
                && let Some(id) = crate::levels::hit_section(
                    &draw.view,
                    draw.response.rect,
                    loaded.summary.origin_mm[2],
                    self.grid_scene.bounds(&loaded.summary),
                    &self.tools.definitions.levels,
                    pos,
                )
            {
                if ctrl {
                    self.select_level_with_modifier(&id, true);
                } else {
                    self.select_level(&id);
                }
                return;
            }
            if !ctrl
                && let Some((id, name)) = self.hit_hole_only_group(
                    draw.response.rect,
                    &draw.view,
                    self.view_origin(),
                    pos,
                )
            {
                self.select_bolt_group(&id, &name);
                return;
            }
        }
        self.start_select_with_modifier(ray, ctrl);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_3d_view_marks_its_rotation_point_only_during_a_drag() {
        let Some(mut app) = super::super::tests::headless() else {
            return;
        };
        app.preset = super::super::Preset::Trackpad;
        let pane = app.views.active_pane().unwrap();
        let key = pane.key;
        assert!(pane.pivot.is_none());
        assert!(app.editor.selected().is_none());
        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::pos2(30.0, 40.0), vec2(400.0, 300.0));
        let mut draw = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(body.expand(20.0)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let response = ui.interact(
                        body,
                        egui::Id::unique("rotation-marker-test"),
                        egui::Sense::click_and_drag(),
                    );
                    app.draw_pane(ui, key, body, response, Some((false, false)))
                        .unwrap();
                },
            );
            let mark = output.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Circle(ring)
                    if ring.radius == 7.0 && ring.stroke.color == theme::BRAND =>
                {
                    Some(ring.center)
                }
                _ => None,
            });
            output.drop_without_applying_deltas();
            mark
        };
        let start = body.center() + vec2(30.0, 20.0);
        let end = start + vec2(18.0, 12.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(draw(vec![egui::Event::PointerMoved(start)]), None);
        assert_eq!(draw(vec![button(start, true)]), None);
        let mark = draw(vec![egui::Event::PointerMoved(end)]).unwrap();
        assert!(mark.distance(body.center()) < 0.01);
        assert_eq!(draw(vec![]), Some(mark));
        assert_eq!(draw(vec![button(end, false)]), None);
    }

    #[test]
    fn a_window_takes_what_is_inside_and_a_crossing_what_it_touches() {
        let area = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let inside = [egui::pos2(10.0, 10.0), egui::pos2(90.0, 90.0)];
        let across = [egui::pos2(50.0, 50.0), egui::pos2(150.0, 150.0)];
        let outside = [egui::pos2(200.0, 200.0), egui::pos2(250.0, 250.0)];
        assert!(area_takes(area, &inside, false));
        assert!(!area_takes(area, &across, false));
        assert!(area_takes(area, &across, true));
        assert!(!area_takes(area, &outside, true));
        assert!(!area_takes(area, &[], true));
    }

    #[test]
    fn a_box_outline_has_twelve_edges_around_its_bounds() {
        let edges = box_edges(beamcraft_engine::Aabb {
            min: [0.0, 0.0, 0.0],
            max: [300.0, 150.0, 20.0],
        });
        assert_eq!(edges.len(), 12);
        assert!(edges.contains(&[[0.0, 0.0, 0.0], [300.0, 0.0, 0.0]]));
        assert!(edges.contains(&[[300.0, 150.0, 20.0], [0.0, 150.0, 20.0]]));
    }

    #[test]
    fn a_selected_bolt_group_outlines_its_bounds() {
        // Issue 584 item 9: the group's merged mesh carries no semantic features, so the
        // selection outline fell back to nothing and the viewport stayed unchanged. The
        // display bounds step in; a plate on the same snapshot keeps its own edges.
        let cli = super::super::tests::workspace_cli();
        assert!(
            cli.is_file(),
            "build beamcraft-cli before native modelling tests"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("bc-584d-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("model");
        let bare = |args: &[&str]| {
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
        let run = |args: &[&str]| {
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
        bare(&[
            "create-project",
            "--parent",
            root.to_str().unwrap(),
            "--name",
            "model",
        ]);
        for (name, z) in [("PA", "0"), ("PB", "10")] {
            let mut args = vec![
                "create-plate",
                "--width",
                "300",
                "--length",
                "150",
                "--thickness",
                "10",
                "--name",
                name,
            ];
            if z != "0" {
                args.extend(["--translation", "0,0,10"]);
            }
            let output = std::process::Command::new(&cli)
                .args(&args)
                .args(["--store", store.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
        let listing = run(&["inspect-elements"]);
        let plates = |listing: &beamcraft_json::Json| {
            listing
                .get("plates")
                .and_then(|j| j.array())
                .unwrap()
                .iter()
                .filter_map(|p| p.get("element_id").ok().and_then(|j| j.string().ok()))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let parts = plates(&listing);
        assert_eq!(parts.len(), 2, "the two plates are listed");
        let plate = parts.first().unwrap().clone();
        let parts = parts.join(",");
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/libraries/synthetic-fasteners.usda");
        bare(&[
            "create-bolt-group",
            "--store",
            store.to_str().unwrap(),
            "--name",
            "BG",
            "--parts",
            &parts,
            "--fastener-library",
            library.to_str().unwrap(),
            "--designation",
            "SYN-BOLT-12x50",
            "--point1",
            "0,75,0",
            "--point2",
            "300,75,0",
            "--plane-normal",
            "0,0,1",
            "--offset-start",
            "50",
            "--count",
            "3",
            "--pitch",
            "100",
        ]);
        let listing = run(&["bolts"]);
        let groups = listing.get("bolt_groups").and_then(|j| j.array()).unwrap();
        assert_eq!(groups.len(), 1, "the group is committed");
        let group = groups
            .first()
            .and_then(|g| g.get("id").ok())
            .and_then(|j| j.string().ok())
            .map(str::to_owned)
            .unwrap_or_else(|| panic!("the group lists its id"));
        let snapshot = crate::source::load_store(&store).unwrap();
        let id = beamcraft_engine::ElementId::parse(&group).unwrap();
        assert!(
            beamcraft_engine::query::feature::element_edges(&snapshot, &id).is_err(),
            "the merged mesh carries no semantic features"
        );
        let edges = selection_edges(&snapshot, &group);
        assert_eq!(
            edges.len(),
            12,
            "the bounds outline the selected group: {edges:?}"
        );
        // The primary path is untouched where features exist.
        assert!(
            beamcraft_engine::query::feature::element_edges(
                &snapshot,
                &beamcraft_engine::ElementId::parse(&plate).unwrap()
            )
            .is_ok(),
            "a plate keeps its semantic edges"
        );
        assert!(!selection_edges(&snapshot, &plate).is_empty());
    }
}
