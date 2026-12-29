// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Modelling properties and point-driven creation on the existing command adapters.

use super::{App, View, choice_combo, field, ground_point, workbench::Bench};
use crate::tools::{ToolError, ToolKind};
use beamcraft_engine::query::pick::{
    SnapContext, SnapCursor, SnapKind, SnapQuery, SnapSources, snap_intersection, snap_with_context,
};
use beamcraft_engine::work_plane::WorkPlane;

#[derive(Clone, Copy)]
pub(super) enum SnapGesture {
    PlacePoint,
    PlaceContour,
    DragPoint {
        from: Option<[f64; 3]>,
        exclude: Option<beamcraft_engine::ElementId>,
    },
}

fn point_at_plane_depth(
    plane: WorkPlane,
    point: [f64; 3],
    depth: f64,
) -> Result<[f64; 3], ToolError> {
    let coordinate_error =
        |e: beamcraft_model::command::CommandError| ToolError::local("INVALID_ARGUMENT", e.message);
    let [x, y, _] = plane.to_local(point).map_err(coordinate_error)?;
    plane.to_world([x, y, depth]).map_err(coordinate_error)
}

/// A labelled drop-down that keeps one of `options`' tokens in `value`.
/// The sides a plate's thickness is laid off from, as `--thickness-side` tokens and their names.
pub(super) const THICKNESS_SIDES: &[(&str, &str)] =
    &[("top", "Top"), ("middle", "Middle"), ("bottom", "Bottom")];

/// Whether the vertical guide plane through the world XY segment `a`..`b` is seen edge-on
/// along `direction`: the view direction lies in the plane, within about one degree.
fn guide_edge_on(direction: [f64; 3], [ax, ay]: [f64; 2], [bx, by]: [f64; 2]) -> bool {
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx.hypot(dy);
    let [rx, ry, rz] = direction;
    let norm = (rx * rx + ry * ry + rz * rz).sqrt();
    if !(length > 0.0 && length.is_finite() && norm > 0.0 && norm.is_finite()) {
        return false;
    }
    // The guide's horizontal normal is (-dy, dx, 0) / length.
    ((-dy * rx + dx * ry) / (length * norm)).abs() <= 0.02
}

pub(super) fn token_combo(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    value: &mut String,
    options: &[(&str, &str)],
) {
    let shown = options
        .iter()
        .find(|(token, _)| *token == value.as_str())
        .map_or("", |(_, name)| *name);
    crate::kit::prop_row(ui, label, |ui| {
        egui::ComboBox::from_id_salt(id)
            .width(ui.available_width())
            .truncate()
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for (token, name) in options {
                    ui.selectable_value(value, (*token).to_owned(), *name);
                }
            });
    });
}

/// The drop-down of the environment's presets for the active part kind; picking one refills the
/// form (every field stays editable). Nothing is drawn when the environment has no preset.
fn preset_combo(ui: &mut egui::Ui, tools: &mut crate::tools::Tools) {
    let kind = tools.active_preset_kind();
    let options: Vec<(String, String)> = tools
        .presets_of(kind)
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect();
    if options.is_empty() {
        return;
    }
    let chosen = tools.chosen_preset.clone();
    // In the panel's type row, as the view properties show theirs: the chosen preset's name,
    // or "Presets…" once a field was changed by hand.
    let selected = options
        .iter()
        .find(|(id, _)| Some(id) == chosen.as_ref())
        .map_or("Presets…", |(_, name)| name.as_str())
        .to_owned();
    let mut picked = None;
    egui::ComboBox::from_id_salt("part-preset")
        .width((ui.available_width() - crate::kit::FIT).max(80.0))
        .selected_text(selected)
        .truncate()
        .show_ui(ui, |ui| {
            for (id, name) in &options {
                if ui
                    .selectable_label(Some(id) == chosen.as_ref(), name)
                    .clicked()
                {
                    picked = Some(id.clone());
                }
            }
        });
    if let Some(id) = picked {
        tools.use_preset(kind, Some(&id));
    }
}

/// The marker and caption of the snap the pointer resolved to, shared by every point pick.
pub(super) fn paint_snap_marker(
    painter: &egui::Painter,
    pos: egui::Pos2,
    kind: SnapKind,
    color: egui::Color32,
) {
    let rect = egui::Rect::from_center_size(pos, egui::vec2(16.0, 16.0));
    let label = match kind {
        SnapKind::Midpoint => "Midpoint",
        SnapKind::Center => "Axis center",
        SnapKind::GridIntersection => "Grid intersection",
        SnapKind::Intersection => "Part intersection",
        SnapKind::Edge | SnapKind::Axis | SnapKind::GridLine => "On line",
        SnapKind::Perpendicular => "Perpendicular",
        SnapKind::ConstructionPoint => "Construction point",
        SnapKind::ConstructionCenter => "Construction center",
        SnapKind::ConstructionLine | SnapKind::ConstructionCircle => "On construction line",
        SnapKind::ConstructionPlane => "On construction plane",
        SnapKind::GridEnd => "Grid end",
        SnapKind::AxisEnd => "Axis end",
        SnapKind::Vertex | SnapKind::ConstructionEnd => "Endpoint",
    };
    super::switches::snap_marker(painter, rect, kind, color);
    painter.text(
        pos + egui::vec2(12.0, -14.0),
        egui::Align2::LEFT_BOTTOM,
        label,
        egui::FontId::proportional(12.0),
        color,
    );
}

impl App {
    pub(super) fn finish_creation_gesture(
        &mut self,
        response: &egui::Response,
        view: &View,
    ) -> bool {
        if self.other_command_running() {
            return false;
        }
        // Ctrl+Shift+middle click sets the rotation point; it never finishes a tool.
        let pivot_click = response
            .ctx
            .input(|i| i.modifiers.ctrl && i.modifiers.shift)
            && response.clicked_by(egui::PointerButton::Middle);
        if pivot_click {
            return false;
        }
        let finish_click = response.clicked_by(egui::PointerButton::Secondary)
            || response.clicked_by(egui::PointerButton::Middle);
        let enter_finish = !response.ctx.egui_wants_keyboard_input()
            && response.ctx.input(|i| i.key_pressed(egui::Key::Enter));
        if self.bench == Bench::Bolt
            && (response.clicked_by(egui::PointerButton::Middle) || enter_finish)
            && self.finish_bolt_parts()
        {
            return true;
        }
        if (response.clicked_by(egui::PointerButton::Middle) || enter_finish)
            && self.finish_fit_parts()
        {
            return true;
        }
        // Enter ends a weld line with the other typed keys, which may give it a distance first.
        if finish_click && self.finish_weld_line() {
            return true;
        }
        if self.beam_mode && finish_click {
            self.set_bench(Bench::Select);
            return true;
        }
        if !self.plate_mode {
            return false;
        }
        let close_marker = response.clicked_by(egui::PointerButton::Primary)
            && response.interact_pointer_pos().is_some_and(|point| {
                self.plate_draft.closes_near(
                    response.rect,
                    view,
                    self.loaded
                        .as_ref()
                        .map_or([0.0; 3], |l| l.summary.origin_mm),
                    point,
                )
            });
        if close_marker
            || response.clicked_by(egui::PointerButton::Secondary)
            || response.clicked_by(egui::PointerButton::Middle)
        {
            self.finish_plate();
            return true;
        }
        false
    }
    /// The last point the running gesture picked, the start of a perpendicular snap: a
    /// plate's last corner, a beam's start, the origin of a copy or move, or the first point
    /// of a grid line or bolt group.
    pub(super) fn last_picked_point(&self) -> Option<[f64; 3]> {
        if self.ctrl_reference.is_some() {
            return self.ctrl_reference;
        }
        if self.plate_mode {
            return self.plate_draft.points().last().copied();
        }
        if self.beam_mode {
            return self.beam.start();
        }
        if let Some(two) = &self.two_point {
            return two.from;
        }
        if self.bolt_picking_point() {
            return self.bolt.point1;
        }
        if self.weld_picking_point() {
            return self.weld.points.last().copied();
        }
        self.grid_line_start_point()
    }

    /// Whether the pointer is picking a point outside plate and member placement: a copy or
    /// move by two points, the two points of a bolt group, the points of a weld line, a hole location, the points of a
    /// line or plane tool, or a leader endpoint.
    pub(super) fn picking_point(&self) -> bool {
        self.two_point.is_some()
            || self.bolt_picking_point()
            || self.weld_picking_point()
            || self.bench == super::workbench::Bench::Hole
            || (self.line_tool().is_some() && self.fit.parts_done)
            || (self.bench == super::workbench::Bench::Annotations
                && self.annotation.tool == super::annotation_panel::Tool::Leader
                && self.annotation.leader_end.is_none())
    }

    /// What the plate, beam, column or brace tool waits for next, for the status bar.
    pub(crate) fn creation_prompt(&self) -> Option<&'static str> {
        use super::workbench::Bench;
        match self.bench {
            Bench::Plate if self.tools.plate.by_size => Some(
                "Click the centre of the plate (Ctrl+click a reference point, aim, type an offset \
                 and press Enter). Width runs along the work plane's X, length along its Y.",
            ),
            Bench::Plate => Some(
                "Pick the contour vertices (aim, type a length and press Enter). Enter, \
                 right-click or wheel-click creates the plate.",
            ),
            Bench::Column if self.beam.start().is_none() => Some(
                "Click the base point (Ctrl+click a reference point, aim, type an offset and \
                 press Enter). The top follows the level or height.",
            ),
            Bench::Beam | Bench::Column | Bench::Brace if self.beam.start().is_some() => Some(
                "Pick the end point, or aim, type a length and press Enter. Right-click ends \
                 the tool.",
            ),
            Bench::Beam | Bench::Brace => Some(
                "Pick the start point (Ctrl+click a reference point for an offset), then the \
                 end point.",
            ),
            _ => None,
        }
    }

    pub(super) fn creation_point(
        &self,
        ray: crate::edit::Ray,
        planar: bool,
    ) -> Result<[f64; 3], ToolError> {
        self.creation_hit(ray, planar).map(|(point, _)| point)
    }

    /// Plane of a face-on view. Orthographic orbit views still pick in 3D.
    pub(super) fn flat_pick_plane(&self) -> Option<WorkPlane> {
        let camera = &self.views.active_pane()?.camera;
        if !camera.is_orthographic() {
            return None;
        }
        let [x, y, z, _] = camera.view(1.0).ok()?.back;
        let aligned = |normal: [f64; 3]| {
            let dot = [x, y, z]
                .map(f64::from)
                .into_iter()
                .zip(normal)
                .map(|(view, normal)| view * normal)
                .sum::<f64>();
            dot.abs() > 1.0 - 1e-7
        };
        if let Some(view) = self.views.active_view().filter(|view| !view.is_default)
            && aligned(view.plane.normal())
        {
            return Some(view.plane);
        }
        [
            ("xy", [0.0, 0.0, 1.0]),
            ("xz", [0.0, 1.0, 0.0]),
            ("yz", [1.0, 0.0, 0.0]),
        ]
        .into_iter()
        .find(|(_, normal)| aligned(*normal))
        .and_then(|(plane, _)| WorkPlane::parallel(plane, 0.0).ok())
    }

    /// Whether a grid-line snap lies where the user sees the line. A grid line stands for a
    /// vertical guide plane: seen edge-on (a plan, or an elevation across the line) the whole
    /// guide shows as the line, so any height on it counts. Seen at an angle or face-on (an
    /// elevation along the line) the guide covers the view, and only the line's drawn trace at
    /// Z = 0 counts.
    fn grid_line_seen(
        &self,
        hit: &beamcraft_engine::query::pick::SnapCandidate,
        direction: [f64; 3],
        near: impl Fn([f64; 3]) -> bool,
    ) -> bool {
        use beamcraft_engine::grid_query::{local_to_world, segments};
        let segment = hit.grid.as_ref().and_then(|identity| {
            let grid = self
                .grid_scene
                .query_grids
                .iter()
                .find(|g| g.id == hit.element_id)?;
            let segment = segments(grid)
                .ok()?
                .into_iter()
                .find(|s| s.axis_id == identity.axis_id)?;
            Some((
                local_to_world(grid, segment.start),
                local_to_world(grid, segment.end),
            ))
        });
        if segment.is_some_and(|(a, b)| guide_edge_on(direction, a, b)) {
            return true;
        }
        let [x, y, _] = hit.point_world_mm;
        near([x, y, 0.0])
    }

    /// Resolve the preview and click through exactly the same coordinate path.
    pub(super) fn creation_hit(
        &self,
        ray: crate::edit::Ray,
        planar: bool,
    ) -> Result<([f64; 3], Option<SnapKind>), ToolError> {
        let draft_plane = planar
            .then(|| {
                beamcraft_engine::coordinate::contour_frame(
                    self.plate_draft.points(),
                    self.tools.plane,
                )
                .ok()
            })
            .flatten();
        let flat_plane = self.flat_pick_plane();
        let fallback_plane = flat_plane
            .or(draft_plane)
            .or(self.tools.plane)
            .unwrap_or_else(|| {
                let origin = self.plate_draft.points().last().copied().unwrap_or([0.; 3]);
                beamcraft_engine::work_plane::WorkPlane::new(origin, [1., 0., 0.], [0., 1., 0.])
                    .unwrap_or_default()
            });
        let aimed = if planar || flat_plane.is_some() {
            fallback_plane.ray_point(ray.origin, ray.direction)
        } else {
            let on_work_plane = self
                .tools
                .plane
                .and_then(|plane| plane.ray_point(ray.origin, ray.direction));
            match on_work_plane {
                Some(point) => Some(point),
                None => self.free_point(&ray)?,
            }
        };
        // A ray that meets neither the model nor a plane can still pass by a corner.
        let point = aimed.unwrap_or_else(|| self.point_along(&ray));
        // Only a face-on view and a started contour hold the snap to a plane. A turned view keeps
        // its plane for free points alone, so every point it shows can be snapped to.
        let plane = if flat_plane.is_some() {
            flat_plane
        } else if planar {
            draft_plane
        } else {
            None
        };
        // The active pane is where the pointer picks: its camera and its image height.
        let pane = self
            .views
            .active_pane()
            .ok_or_else(|| ToolError::local("INVALID_ARGUMENT", "Open a view to pick in."))?;
        let view = pane
            .camera
            .view(pane.target.aspect())
            .map_err(|e| ToolError::local("INVALID_ARGUMENT", e.to_string()))?;
        let gesture = if planar {
            SnapGesture::PlaceContour
        } else {
            SnapGesture::PlacePoint
        };
        let (target, kind) =
            self.snap_target(ray, point, plane, &view, pane.body.height(), gesture)?;
        if aimed.is_none() && kind.is_none() {
            return Err(ToolError::local(
                "INVALID_ARGUMENT",
                "Aim at the model or the active work plane.",
            ));
        }
        if planar
            && self.distance_input.is_empty()
            && kind == Some(SnapKind::Vertex)
            && self.plate_draft.points().first() == Some(&target)
            && self.plate_draft.points().len() >= 3
        {
            return Ok((target, kind));
        }
        self.constrain_creation(target, kind, ray, planar)
    }

    /// Where `ray` meets the shown model, else the active view's plane, else the ground.
    fn free_point(&self, ray: &crate::edit::Ray) -> Result<Option<[f64; 3]>, ToolError> {
        let on_model = match &self.loaded {
            // An active model view hits only what it shows (V12); the display cut hides in the
            // picture, so picks and snaps skip it too (issue 569 item 17).
            Some(loaded) => match self.views.active_view() {
                Some(view) => beamcraft_engine::views::pick_visible_except(
                    &loaded.snapshot,
                    view,
                    ray.origin,
                    ray.direction,
                    beamcraft_engine::query::pick::SelectionFilter::ALL,
                    &std::collections::BTreeSet::new(),
                    self.cut.as_ref(),
                    false,
                ),
                None => beamcraft_engine::views::pick_kept(
                    &loaded.snapshot,
                    ray.origin,
                    ray.direction,
                    beamcraft_engine::query::pick::SelectionFilter::ALL,
                    &std::collections::BTreeSet::new(),
                    self.cut.as_ref(),
                    false,
                ),
            }
            .map_err(|e| ToolError::local("INVALID_ARGUMENT", e.to_string()))?
            .map(|hit| hit.point_world_mm),
            None => None,
        };
        Ok(on_model
            // Empty space lands on the active view's own plane, as in Tekla: a beam drawn in a
            // level plan sits at that level, never silently at the ground.
            .or_else(|| {
                self.views
                    .active_view()
                    .filter(|view| !view.is_default)
                    .and_then(|view| view.plane.ray_point(ray.origin, ray.direction))
            })
            .or_else(|| ground_point(ray)))
    }

    /// The point of `ray` abreast of the model origin: the depth a snap is measured at when the
    /// ray itself meets nothing.
    fn point_along(&self, ray: &crate::edit::Ray) -> [f64; 3] {
        let along = self
            .view_origin()
            .iter()
            .zip(ray.origin)
            .zip(ray.direction)
            .map(|((to, from), d)| (to - from) * d)
            .sum::<f64>()
            .max(1.0);
        let [x, y, z] = ray.origin;
        let [dx, dy, dz] = ray.direction;
        [x + dx * along, y + dy * along, z + dz * along]
    }

    /// The kinds of point a click takes, and whether it takes the nearest one on a line. A chamfer
    /// and a weld line run along edges, so their tools find edges whatever the switches say.
    pub(super) fn placement_snaps(&self) -> (Vec<SnapKind>, bool) {
        let mut kinds = self.selection.snap_kinds();
        let edges =
            self.line_tool() == Some(super::fit_panel::LineTool::Edge) || self.weld_picking_point();
        if edges && !kinds.contains(&SnapKind::Edge) {
            kinds.push(SnapKind::Edge);
        }
        (kinds, edges || self.selection.snap_nearest)
    }

    /// Finds the nearby target using the snap switches and the supplied construction plane.
    pub(super) fn snap_target(
        &self,
        ray: crate::edit::Ray,
        point: [f64; 3],
        plane: Option<WorkPlane>,
        view: &View,
        viewport_height: f32,
        gesture: SnapGesture,
    ) -> Result<([f64; 3], Option<SnapKind>), ToolError> {
        let viewport_height = viewport_height.max(1.0);
        let scene_origin = self
            .loaded
            .as_ref()
            .map_or([0.0; 3], |l| l.summary.origin_mm);
        // Ten logical screen pixels, independent of zoom and monitor scaling. The broad world
        // band includes the foreshortened plane; the final screen test keeps the aperture round.
        let [tan, aspect, _, _] = view.params;
        let orthographic = view.mode.first().is_some_and(|v| *v > 0.5);
        let depth = point
            .iter()
            .zip(ray.origin)
            .zip(view.back)
            .map(|((p, o), b)| (o - p) * f64::from(b))
            .sum::<f64>()
            .abs();
        let scale = if orthographic {
            f64::from(tan)
        } else {
            depth * f64::from(tan)
        };
        let mm_per_pixel = 2.0 * scale / f64::from(viewport_height);
        let guide_plane = self
            .tools
            .plane
            .filter(|_| !matches!(gesture, SnapGesture::DragPoint { .. }));
        let slope = plane
            .or(guide_plane)
            .map_or(1.0, |plane| {
                plane
                    .normal()
                    .iter()
                    .zip(ray.direction)
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
                    .abs()
            })
            .max(0.01);
        let radius = (10.0 * mm_per_pixel / slope).clamp(0.001, 1_000_000.0);
        let screen_distance = |p: [f64; 3]| -> Option<f64> {
            let direction_ndc = |basis: &[f32; 4]| {
                ray.direction
                    .iter()
                    .zip(basis)
                    .map(|(a, b)| a * f64::from(*b))
                    .sum::<f64>()
            };
            let forward = -direction_ndc(&view.back);
            if forward <= 0.0 {
                return None;
            }
            let [nx, ny] = if orthographic {
                let origin = std::array::from_fn(|i| {
                    (ray.origin.get(i).copied().unwrap_or(0.0)
                        - scene_origin.get(i).copied().unwrap_or(0.0)) as f32
                });
                let [x, y, _] = view.project(origin);
                [f64::from(x), f64::from(y)]
            } else {
                [
                    direction_ndc(&view.right) / forward / f64::from(tan * aspect),
                    direction_ndc(&view.up) / forward / f64::from(tan),
                ]
            };
            let local = std::array::from_fn(|i| {
                (p.get(i).copied().unwrap_or(0.0) - scene_origin.get(i).copied().unwrap_or(0.0))
                    as f32
            });
            let [x, y, z] = view.project(local);
            if !(0.0..=1.0).contains(&z) {
                return None;
            }
            Some(
                ((f64::from(x) - nx) * f64::from(aspect)).hypot(f64::from(y) - ny)
                    * f64::from(viewport_height)
                    * 0.5,
            )
        };
        if matches!(gesture, SnapGesture::PlaceContour)
            && self.distance_input.is_empty()
            && self.plate_draft.points().len() >= 3
            && let Some(first) = self.plate_draft.points().first()
            && screen_distance(*first).is_some_and(|d| d <= 10.0)
        {
            return Ok((*first, Some(SnapKind::Vertex)));
        }
        let (kinds, nearest) = self.placement_snaps();
        if !kinds.is_empty()
            && let Some(loaded) = &self.loaded
        {
            // The cut's kept half-spaces: a snap target they hide never offers itself (issue
            // 569 item 17), like the view's own slab and work area below.
            let cut_planes = self.cut.as_ref().and_then(|cut| cut.effective().ok());
            // A view that hides the grid kind hides its lines, so it hides its snaps too
            // (issue 569 item 13, the review on the 1111 batch): `grids_shown` is only the
            // pane's guides switch.
            let shown = self.views.active_view();
            let grids = if self.grids_shown()
                && shown.is_none_or(|v| v.shows_kind(beamcraft_engine::ElementKind::Grid))
            {
                self.grid_scene.query_grids.as_slice()
            } else {
                &[]
            };
            let aperture = (20.0 * f64::from(tan) / f64::from(viewport_height)).min(0.1);
            let cursor = if orthographic {
                SnapCursor::orthographic(
                    ray.origin,
                    ray.direction,
                    (10.0 * mm_per_pixel).clamp(0.001, 1_000_000.0),
                )
            } else {
                SnapCursor::new(ray.origin, ray.direction, aperture)
            }
            .map_err(|e| ToolError::local("INVALID_ARGUMENT", e.to_string()))?;
            let joint = if kinds.contains(&SnapKind::Intersection) {
                // A flat view uses its drawing plane for the result, even when the visible joint
                // lies in front of or behind that plane.
                let flat = self.flat_pick_plane();
                let joint_plane = if flat == plane && orthographic {
                    None
                } else {
                    plane
                };
                let joint = snap_intersection(
                    &loaded.uploaded.joint_segments,
                    cursor,
                    joint_plane,
                    |segment, point| {
                        segment.normals.iter().all(|normal| {
                            normal
                                .iter()
                                .zip(ray.direction)
                                .map(|(a, b)| a * b)
                                .sum::<f64>()
                                <= 1e-5
                        }) && shown.is_none_or(|view| view.contains(point))
                            && cut_planes.as_ref().is_none_or(|planes| {
                                planes.iter().all(|plane| plane.distance(point) >= 0.0)
                            })
                            && screen_distance(point).is_some_and(|d| d <= 10.0)
                    },
                );
                if let Some(point) = joint
                    && let Some(distance) = screen_distance(point)
                {
                    let point = if let Some(flat) = flat.filter(|_| joint_plane.is_none()) {
                        point_at_plane_depth(flat, point, 0.0)?
                    } else {
                        point
                    };
                    Some((point, distance))
                } else {
                    None
                }
            } else {
                None
            };
            let joint = joint.map(|(point, distance)| (point, distance, SnapKind::Intersection));
            // The middle of a visible joint line is a midpoint like the middle of a part edge.
            let joint = if kinds.contains(&SnapKind::Midpoint) {
                let flat = self.flat_pick_plane();
                let on_plane = if flat == plane && orthographic {
                    None
                } else {
                    plane
                };
                loaded
                    .uploaded
                    .joint_segments
                    .iter()
                    .filter_map(|segment| {
                        let [a, b] = segment.points;
                        let mid = [
                            (a[0] + b[0]) * 0.5,
                            (a[1] + b[1]) * 0.5,
                            (a[2] + b[2]) * 0.5,
                        ];
                        let seen = segment.normals.iter().all(|normal| {
                            normal
                                .iter()
                                .zip(ray.direction)
                                .map(|(a, b)| a * b)
                                .sum::<f64>()
                                <= 1e-5
                        }) && shown.is_none_or(|view| view.contains(mid))
                            && cut_planes
                                .as_ref()
                                .is_none_or(|planes| planes.iter().all(|p| p.distance(mid) >= 0.0));
                        let distance = screen_distance(mid).filter(|d| *d <= 10.0)?;
                        let on = on_plane.is_none_or(|plane| {
                            plane.to_local(mid).is_ok_and(|[_, _, z]| z.abs() <= 1e-6)
                        });
                        (seen && on).then_some((mid, distance))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .and_then(|(mid, distance)| {
                        let mid = match flat.filter(|_| on_plane.is_none()) {
                            Some(flat) => point_at_plane_depth(flat, mid, 0.0).ok()?,
                            None => mid,
                        };
                        // The middle wins over the line it lies on.
                        joint
                            .is_none_or(|(_, line, _)| distance <= line + 1e-6)
                            .then_some((mid, distance, SnapKind::Midpoint))
                    })
                    .or(joint)
            } else {
                joint
            };
            let (from, excluded) = match gesture {
                SnapGesture::PlacePoint | SnapGesture::PlaceContour => {
                    (self.last_picked_point(), None)
                }
                SnapGesture::DragPoint { from, exclude } => (from, exclude),
            };
            let dragging = matches!(gesture, SnapGesture::DragPoint { .. });
            // A face-on view draws on its own plane (a plan installs it as the work plane): what
            // it shows snaps at any depth and lands on that plane, as its edges always did.
            let drawing_on_view = plane.is_some() && plane == self.flat_pick_plane();
            let line_projection = plane.filter(|plane| {
                orthographic
                    && (dragging || drawing_on_view || self.tools.plane.is_none())
                    && plane
                        .normal()
                        .into_iter()
                        .zip(view.back)
                        .map(|(normal, back)| normal * f64::from(back))
                        .sum::<f64>()
                        .abs()
                        > 1.0 - 1e-7
            });
            let context = SnapContext {
                grids,
                member_axes: &self.grid_scene.member_axes,
                // T02: construction objects reach the UI snap context with the UI slice that
                // displays them; the engine and the CLI resolve them already.
                construction: &[],
                plane,
                guide_plane,
                line_projection,
                cursor: Some(cursor),
                sources: SnapSources {
                    geometry: kinds.contains(&SnapKind::Edge) || self.selection.snap_geometry,
                    ..self.selection.snap_sources()
                },
                nearest,
                from,
            };
            // The candidates under the cursor in priority order: exact points first (a vertex,
            // a midpoint — of a part edge or of a joint line — by screen distance), then the
            // nearest point on a joint line, then the nearest lines. A nearby line never steals
            // an exact point; Tab cycles through the rest (`snap_cycle`).
            let mut points: Vec<([f64; 3], SnapKind, f64)> = Vec::new();
            let mut lines: Vec<([f64; 3], SnapKind, f64)> = Vec::new();
            for discrete in [true, false] {
                let kinds = kinds
                    .iter()
                    .copied()
                    .filter(|kind| {
                        if *kind == SnapKind::Intersection {
                            return false;
                        }
                        let point_kind =
                            !matches!(kind, SnapKind::Axis | SnapKind::Edge | SnapKind::GridLine);
                        point_kind == discrete
                    })
                    .collect::<Vec<_>>();
                if kinds.is_empty() {
                    continue;
                }
                let result = snap_with_context(
                    &loaded.snapshot,
                    &SnapQuery {
                        point_mm: point,
                        radius_mm: radius,
                        kinds,
                        max_hits: 64,
                    },
                    &context,
                )
                .map_err(|error| ToolError::local("INVALID_ARGUMENT", error.to_string()))?;
                let found = result
                    .candidates
                    .iter()
                    .filter(|hit| excluded != Some(hit.element_id))
                    // The active view snaps only to what it shows (V12), and what the window
                    // cut hides never offers itself either (issue 569 item 17).
                    .filter(|hit| {
                        cut_planes.as_ref().is_none_or(|planes| {
                            planes
                                .iter()
                                .all(|plane| plane.distance(hit.point_world_mm) >= 0.0)
                        })
                    })
                    .filter(|hit| {
                        self.views.active_view().is_none_or(|view| {
                            view.contains(hit.point_world_mm)
                                && loaded
                                    .snapshot
                                    .element(&hit.element_id)
                                    .is_none_or(|e| view.shows_kind(e.kind))
                        })
                    })
                    // A grid line seen face-on covers the whole view; it counts only on its trace.
                    .filter(|hit| {
                        hit.kind != SnapKind::GridLine
                            || self.grid_line_seen(hit, ray.direction, |p| {
                                screen_distance(p).is_some_and(|d| d <= 10.0)
                            })
                    })
                    .filter_map(|hit| {
                        screen_distance(hit.point_world_mm)
                            .filter(|d| *d <= 10.0)
                            .map(|d| (hit.point_world_mm, hit.kind, d))
                    });
                if discrete {
                    points.extend(found);
                } else {
                    lines.extend(found);
                }
            }
            let mut joint_line = None;
            match joint {
                Some((at, distance, SnapKind::Midpoint)) => {
                    points.push((at, SnapKind::Midpoint, distance));
                }
                Some((at, distance, kind)) => joint_line = Some((at, kind, distance)),
                None => {}
            }
            // While a grip drags, the perpendicular foot leads: it is what the drag aims for.
            let order = |a: &([f64; 3], SnapKind, f64), b: &([f64; 3], SnapKind, f64)| {
                let preferred = |kind| dragging && kind == SnapKind::Perpendicular;
                preferred(b.1)
                    .cmp(&preferred(a.1))
                    .then_with(|| a.2.total_cmp(&b.2))
            };
            points.sort_by(order);
            lines.sort_by(order);
            let mut candidates: Vec<([f64; 3], SnapKind)> = Vec::new();
            for (at, kind, _) in points.into_iter().chain(joint_line).chain(lines) {
                // One entry per place and kind: two parts sharing a corner offer it once.
                let same = |(other, other_kind): &([f64; 3], SnapKind)| {
                    *other_kind == kind && other.iter().zip(at).all(|(a, b)| (a - b).abs() <= 1e-6)
                };
                if !candidates.iter().any(same) {
                    candidates.push((at, kind));
                }
            }
            if let Some(len) = std::num::NonZeroUsize::new(candidates.len())
                && let Some((at, kind)) = candidates.get(self.snap_cycle % len)
            {
                return Ok((*at, Some(*kind)));
            }
        }
        Ok((point, None))
    }

    /// Sets a temporary Ctrl+Click reference origin without placing a part, so the user can
    /// aim and type an offset distance in millimetres before committing the placement point.
    pub(super) fn set_ctrl_reference(&mut self, ray: crate::edit::Ray, planar: bool) {
        if self.other_command_running() {
            return;
        }
        let prev_ref = self.ctrl_reference.take();
        let prev_dist = std::mem::take(&mut self.distance_input);
        let prev_aim = self.distance_aim.take();
        match self.creation_point(ray, planar) {
            Ok(point) => {
                self.ctrl_reference = Some(point);
                self.tool_note = Some(Ok(format!(
                    "Reference {}. Aim and type a distance, or type X-800, Y+500 or Z-200. Enter accepts the point.",
                    super::PointText(point)
                )));
            }
            Err(error) => {
                self.ctrl_reference = prev_ref;
                self.distance_input = prev_dist;
                self.distance_aim = prev_aim;
                self.tool_note = Some(Err(error.to_string()));
            }
        }
    }

    pub(super) fn constrain_creation(
        &self,
        point: [f64; 3],
        kind: Option<SnapKind>,
        ray: crate::edit::Ray,
        planar: bool,
    ) -> Result<([f64; 3], Option<SnapKind>), ToolError> {
        let reference = self.last_picked_point();
        let flat = self.flat_pick_plane();
        let Some(mut reference) = reference else {
            return Ok((
                flat.map_or(Ok(point), |plane| point_at_plane_depth(plane, point, 0.0))?,
                kind,
            ));
        };
        let mut aim = self.distance_aim.unwrap_or(point);
        if let Some(plane) = flat {
            if planar || self.plate_mode || self.beam_mode {
                reference = point_at_plane_depth(plane, reference, 0.0)?;
            }
            let [_, _, depth] = plane
                .to_local(reference)
                .map_err(|e| ToolError::local("INVALID_ARGUMENT", e.message))?;
            aim = point_at_plane_depth(plane, aim, depth)?;
        } else if self.selection.orthogonal && kind.is_none() && self.distance_aim.is_none() {
            aim = beamcraft_engine::coordinate::orthogonal_cursor(
                reference,
                ray.origin,
                ray.direction,
                self.tools.plane,
            )
            .map_err(|e| ToolError::local("INVALID_ARGUMENT", e.message))?;
        }
        let resolved = if self.distance_input.is_empty() {
            beamcraft_engine::coordinate::construction_step(
                reference,
                aim,
                None,
                self.selection.orthogonal,
                flat.or(self.tools.plane),
            )
        } else {
            self.typed_creation_step(reference, Some(aim))
        }
        .map_err(|e| ToolError::local("INVALID_ARGUMENT", e.message))?;
        let same = if let Some(plane) = flat {
            let local = |point| {
                plane
                    .to_local(point)
                    .map(|[x, y, _]| [x, y])
                    .map_err(|error| ToolError::local("INVALID_ARGUMENT", error.message))
            };
            local(resolved)?
                .into_iter()
                .zip(local(point)?)
                .all(|(a, b)| (a - b).abs() <= 1e-6)
        } else {
            resolved
                .into_iter()
                .zip(point)
                .all(|(a, b)| (a - b).abs() <= 1e-6)
        };
        Ok((resolved, if same { kind } else { None }))
    }

    fn typed_creation_step(
        &self,
        reference: [f64; 3],
        aim: Option<[f64; 3]>,
    ) -> Result<[f64; 3], beamcraft_model::command::CommandError> {
        let flat = self.flat_pick_plane();
        let reference = match flat.filter(|_| self.plate_mode || self.beam_mode) {
            Some(plane) => {
                let [x, y, _] = plane.to_local(reference)?;
                plane.to_world([x, y, 0.0])?
            }
            None => reference,
        };
        let typed_axis = self
            .distance_input
            .trim_start()
            .starts_with(['x', 'X', 'y', 'Y', 'z', 'Z']);
        // X, Y and Z are the axes the corner of the view shows, whatever the view looks along.
        let frame = if typed_axis {
            Some(self.work_axes())
        } else {
            flat.or(self.tools.plane)
        };
        let aim = match (flat, aim) {
            (Some(plane), Some(aim)) => {
                let [x, y, _] = plane.to_local(aim)?;
                let [_, _, depth] = plane.to_local(reference)?;
                Some(plane.to_world([x, y, depth])?)
            }
            _ => aim,
        };
        let result = beamcraft_engine::coordinate::typed_step(
            reference,
            aim,
            &self.distance_input,
            self.selection.orthogonal,
            frame,
        )?;
        if let Some(plane) = flat {
            let [_, _, from] = plane.to_local(reference)?;
            let [_, _, to] = plane.to_local(result)?;
            if (to - from).abs() > 1e-6 {
                return Err(beamcraft_model::command::CommandError::new(
                    beamcraft_model::error::ErrorCode::InvalidArgument,
                    "coordinate",
                    "The offset must lie in the active view plane.",
                ));
            }
        }
        Ok(result)
    }

    pub(super) fn construction_keyboard(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused()
            || self.menu_open
            || self.command_search
            || self.other_command_running()
            || !(self.plate_mode
                || self.beam_mode
                || self.two_point.is_some()
                || self.grid_line.click.is_some()
                || self.picking_point())
        {
            return;
        }
        let typing_mode = self.plate_mode
            || self.beam_mode
            || self.two_point.is_some()
            || self.grid_line.click.is_some()
            || self.bolt_picking_point()
            || self.weld_picking_point();
        let has_ref =
            self.last_picked_point().is_some() || self.selected_points_reference().is_some();
        let events = ctx.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Key {
                    key: egui::Key::O,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if !modifiers.ctrl && !modifiers.alt && !modifiers.command => {
                    self.selection.orthogonal = !self.selection.orthogonal;
                }
                egui::Event::Text(text) if has_ref && typing_mode => {
                    if !text.is_empty()
                        && text.chars().all(|c| {
                            c.is_ascii_digit()
                                || matches!(
                                    c.to_ascii_uppercase(),
                                    'X' | 'Y' | 'Z' | '.' | ',' | '-' | '+'
                                )
                        })
                        && self.distance_input.len().saturating_add(text.len()) <= 64
                    {
                        if self.distance_input.is_empty() {
                            self.distance_aim = if self.plate_mode {
                                self.plate_hover
                            } else {
                                self.beam_hover.or(self.member_cursor)
                            };
                        }
                        self.distance_input.push_str(&text.replace(',', "."));
                    }
                }
                egui::Event::Key {
                    key: egui::Key::Backspace,
                    pressed: true,
                    ..
                } if typing_mode => {
                    if self.distance_input.is_empty() {
                        if self.plate_mode {
                            self.plate_draft.back();
                            self.plate_hover = None;
                        } else if self.weld_picking_point() {
                            self.weld.points.pop();
                        }
                    } else {
                        self.distance_input.pop();
                        if self.distance_input.is_empty() {
                            self.distance_aim = None;
                        }
                    }
                }
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if typing_mode => {
                    let chain = modifiers.ctrl || modifiers.command;
                    if self.distance_input.is_empty() {
                        if self.plate_mode && !chain {
                            self.finish_plate();
                        } else if !chain {
                            self.finish_weld_line();
                        }
                    } else {
                        self.accept_distance(chain);
                    }
                }
                _ => {}
            }
        }
    }

    fn accept_distance(&mut self, chain: bool) {
        let result = (|| {
            let reference = self
                .last_picked_point()
                .or_else(|| self.selected_points_reference())
                .ok_or_else(|| {
                    "Pick the first point (or Ctrl+click a reference point).".to_owned()
                })?;
            let aim = self.distance_aim.or(if self.plate_mode {
                self.plate_hover
            } else {
                self.beam_hover.or(self.member_cursor)
            });
            let point = self
                .typed_creation_step(reference, aim)
                .map_err(|e| e.message)?;
            if chain {
                self.ctrl_reference = Some(point);
                return Ok::<bool, String>(true);
            }
            if self.plate_mode {
                if self.tools.plate.by_size {
                    self.place_plate_by_size_at(point);
                } else {
                    self.plate_draft.push(point).map_err(|e| e.to_string())?;
                }
            } else if self.beam_mode {
                self.accept_member_point(point);
            } else if self.grid_line.click.is_some() {
                self.accept_grid_point(point);
            } else if self.bolt_picking_point() {
                self.accept_bolt_point(point)?;
            } else if self.weld_picking_point() {
                self.accept_weld_point(point)?;
            } else if self.two_point.is_some() {
                if let Some(move_points) = self.two_point.as_mut()
                    && move_points.points.is_some()
                    && move_points.from.is_none()
                {
                    move_points.from = Some(reference);
                }
                self.accept_two_point(point);
            }
            Ok::<bool, String>(false)
        })();
        match result {
            Ok(chained) => {
                self.distance_input.clear();
                self.distance_aim = None;
                self.plate_hover = None;
                if chained {
                    if let Some(point) = self.ctrl_reference {
                        self.tool_note = Some(Ok(format!(
                            "Reference {}. Aim next offset + Ctrl+Enter, or Enter / click to place (Esc clears).",
                            super::PointText(point)
                        )));
                    }
                } else {
                    self.ctrl_reference = None;
                    if self.plate_mode {
                        self.tool_note = None;
                    }
                }
            }
            Err(error) => self.tool_note = Some(Err(error)),
        }
    }

    pub(super) fn create_from_form(&mut self) {
        if self.other_command_running() {
            return;
        }
        if self.tools.active == ToolKind::Plate && self.tools.plate_plane.is_none() {
            self.tools.plate_plane = self.flat_pick_plane();
        }
        match self.tools.preview(&self.source.store) {
            Ok(_) => self.start_commit(),
            Err(error) => {
                self.tools.cancel();
                self.tool_note = Some(Err(error.to_string()));
            }
        }
    }

    pub(super) fn place_plate(&mut self, ray: crate::edit::Ray) {
        if self.other_command_running() {
            return;
        }
        if self.tools.plate.by_size {
            self.place_plate_by_size(ray);
            return;
        }
        match self.creation_point(ray, true) {
            Ok(point) => {
                if self.plate_draft.points().len() >= 3
                    && self.plate_draft.points().first().is_some_and(|first| {
                        first.iter().zip(point).all(|(a, b)| (*a - b).abs() <= 1e-6)
                    })
                {
                    self.finish_plate();
                    return;
                }
                if let Err(error) = self.plate_draft.push(point) {
                    self.tool_note = Some(Err(error.to_string()));
                } else {
                    self.tool_note = None;
                    self.distance_input.clear();
                    self.distance_aim = None;
                }
            }
            Err(error) => self.tool_note = Some(Err(error.to_string())),
        }
    }

    /// One click by size: the clicked point (snapped) is the centre of the typed rectangle, on
    /// the work plane, else the active view's plane, else level with the point.
    fn place_plate_by_size(&mut self, ray: crate::edit::Ray) {
        match self.creation_point(ray, false) {
            Ok(centre) => self.place_plate_by_size_at(centre),
            Err(error) => self.tool_note = Some(Err(error.to_string())),
        }
    }

    fn place_plate_by_size_at(&mut self, centre: [f64; 3]) {
        let plane = self
            .flat_pick_plane()
            .or(self.tools.plane)
            .or_else(|| {
                self.views
                    .active_view()
                    .filter(|view| !view.is_default)
                    .map(|view| view.plane)
            })
            .unwrap_or_default();
        let result = crate::creation::rectangle_corners(
            centre,
            &plane,
            &self.tools.plate.width,
            &self.tools.plate.length,
        )
        .map_err(|e| ToolError::local("INVALID_ARGUMENT", e.to_string()));
        match result {
            Ok(corners) => {
                self.plate_draft.clear();
                for corner in corners {
                    if let Err(error) = self.plate_draft.push(corner) {
                        self.tool_note = Some(Err(error.to_string()));
                        self.plate_draft.clear();
                        return;
                    }
                }
                self.finish_plate();
            }
            Err(error) => self.tool_note = Some(Err(error.to_string())),
        }
    }

    pub(super) fn finish_plate(&mut self) {
        if self.other_command_running() {
            return;
        }
        let flat = self.flat_pick_plane();
        if let Some(plane) = flat
            && self.plate_draft.points().iter().any(|point| {
                !plane
                    .to_local(*point)
                    .is_ok_and(|[_, _, depth]| depth.abs() <= 1e-6)
            })
        {
            self.tool_note = Some(Err(
                "Finish the plate in the view where its contour was drawn.".into(),
            ));
            return;
        }
        match self.plate_draft.spatial_contour(flat.or(self.tools.plane)) {
            Ok((contour, plane)) => {
                self.tools.plate_plane = Some(plane);
                self.tools.plate.contour = contour;
                self.create_from_form();
            }
            Err(error) => self.tool_note = Some(Err(error.to_string())),
        }
    }

    pub(super) fn paint_plate_draft(&self, ui: &egui::Ui, rect: egui::Rect, view: &View) {
        let origin = self
            .loaded
            .as_ref()
            .map_or([0.0; 3], |l| l.summary.origin_mm);
        let project = |point: [f64; 3]| {
            let local = std::array::from_fn(|i| {
                (point.get(i).copied().unwrap_or(0.0) - origin.get(i).copied().unwrap_or(0.0))
                    as f32
            });
            let [x, y, z] = view.project(local);
            (x.is_finite()
                && y.is_finite()
                && x.abs() < 1e5
                && y.abs() < 1e5
                && (0.0..=1.0).contains(&z))
            .then(|| {
                egui::pos2(
                    rect.left() + (x + 1.0) * rect.width() / 2.0,
                    rect.top() + (1.0 - y) * rect.height() / 2.0,
                )
            })
        };
        let painter = ui.painter_at(rect);
        self.paint_distance_entry(ui, rect);
        self.paint_ctrl_reference(ui, rect, view, self.plate_hover);
        let stroke = egui::Stroke::new(2.0, crate::theme::Palette::current(ui).link);
        for pair in self.plate_draft.points().windows(2) {
            if let [a, b] = pair
                && let (Some(a), Some(b)) = (project(*a), project(*b))
            {
                painter.line_segment([a, b], stroke);
            }
        }
        for point in self.plate_draft.points() {
            if let Some(point) = project(*point) {
                painter.circle_filled(point, 4.0, stroke.color);
            }
        }
        if let Some(hover) = self.plate_hover
            && let Some(last) = self.plate_draft.points().last()
            && let (Some(a), Some(b)) = (project(*last), project(hover))
        {
            if self.ctrl_reference.is_some()
                || !self.paint_axis_dimension(&painter, [a, b], *last, hover)
            {
                painter.line_segment([a, b], stroke);
            }
            if self.plate_draft.points().len() >= 2
                && let Some(first) = self.plate_draft.points().first().and_then(|p| project(*p))
            {
                painter.line_segment(
                    [b, first],
                    egui::Stroke::new(1.0, stroke.color.gamma_multiply(0.5)),
                );
            }
        }
        if let Some(hover) = self.plate_hover
            && let Some(pos) = project(hover)
            && let Some(kind) = self.snap_hover
        {
            paint_snap_marker(&painter, pos, kind, stroke.color);
        }
    }

    pub(super) fn paint_member_draft(&self, ui: &egui::Ui, rect: egui::Rect, view: &View) {
        self.paint_distance_entry(ui, rect);
        self.paint_ctrl_reference(ui, rect, view, self.beam_hover.or(self.member_cursor));
        let origin = self
            .loaded
            .as_ref()
            .map_or([0.0; 3], |l| l.summary.origin_mm);
        let project = |point: [f64; 3]| {
            let local = std::array::from_fn(|i| {
                (point.get(i).copied().unwrap_or(0.0) - origin.get(i).copied().unwrap_or(0.0))
                    as f32
            });
            let [x, y, z] = view.project(local);
            (x.is_finite()
                && y.is_finite()
                && x.abs() < 1e5
                && y.abs() < 1e5
                && (0.0..=1.0).contains(&z))
            .then(|| {
                egui::pos2(
                    rect.left() + (x + 1.0) * rect.width() / 2.0,
                    rect.top() + (1.0 - y) * rect.height() / 2.0,
                )
            })
        };
        let color = crate::theme::Palette::current(ui).link;
        if let Some(cursor) = self.member_cursor
            && let Some(pos) = project(cursor)
            && let Some(kind) = self.snap_hover
        {
            paint_snap_marker(&ui.painter_at(rect), pos, kind, color);
        }
        if let (Some(start), Some(end)) = (self.beam.start(), self.beam_hover)
            && let (Some(a), Some(b)) = (project(start), project(end))
        {
            let painter = ui.painter_at(rect);
            if self.ctrl_reference.is_none()
                && self.paint_axis_dimension(&painter, [a, b], start, end)
            {
                return;
            }
            painter.line_segment([a, b], egui::Stroke::new(2.0, color));
            painter.circle_filled(a, 4.0, color);
            painter.circle_filled(b, 4.0, color);
        }
    }

    /// Label an axial placement guide with its displacement along the work plane axes.
    pub(super) fn paint_axis_dimension(
        &self,
        painter: &egui::Painter,
        [a, b]: [egui::Pos2; 2],
        from: [f64; 3],
        to: [f64; 3],
    ) -> bool {
        let typed_axis = self
            .distance_input
            .starts_with(['x', 'X', 'y', 'Y', 'z', 'Z']);
        if !self.selection.orthogonal && !typed_axis {
            return false;
        }
        let frame = self.tools.plane.unwrap_or_default();
        let (Ok([x, y, z]), Ok([tx, ty, tz])) = (frame.to_local(from), frame.to_local(to)) else {
            return false;
        };
        let nonzero = |value: f64| value.abs() > 1e-6;
        if [tx - x, ty - y, tz - z]
            .into_iter()
            .filter(|v| nonzero(*v))
            .count()
            != 1
        {
            return false;
        }
        let axes = self.work_axes();
        let (Ok([x, y, z]), Ok([tx, ty, tz])) = (axes.to_local(from), axes.to_local(to)) else {
            return false;
        };
        let [red, green, blue] = super::axes_mark::COLOURS;
        let axes = [
            ("X", tx - x, red),
            ("Y", ty - y, green),
            ("Z", tz - z, blue),
        ];
        let active: Vec<_> = axes.into_iter().filter(|(_, v, _)| nonzero(*v)).collect();
        let (label, color) = match active.as_slice() {
            [] => return false,
            [(axis, value, color)] => (format!("{axis} {value:+.1} mm"), *color),
            axes => (
                format!(
                    "{} mm",
                    axes.iter()
                        .map(|(axis, value, _)| format!("{axis} {value:+.1}"))
                        .collect::<Vec<_>>()
                        .join(" · ")
                ),
                crate::theme::BRAND,
            ),
        };
        painter.add(egui::Shape::dashed_line(
            &[a, b],
            egui::Stroke::new(2.0, color),
            6.0,
            3.0,
        ));
        painter.circle_filled(a, 3.0, color);
        painter.circle_stroke(b, 5.0, egui::Stroke::new(1.5, color));
        painter.text(
            a.lerp(b, 0.5) - egui::vec2(0.0, 8.0),
            egui::Align2::CENTER_BOTTOM,
            label,
            egui::FontId::proportional(13.0),
            color,
        );
        true
    }

    pub(super) fn paint_ctrl_reference(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        view: &View,
        hover: Option<[f64; 3]>,
    ) {
        let Some(ref_pt) = self.ctrl_reference else {
            return;
        };
        let ref_pt = if let Some(plane) = self.flat_pick_plane() {
            let Ok(reference) = point_at_plane_depth(plane, ref_pt, 0.0) else {
                return;
            };
            reference
        } else {
            ref_pt
        };
        let origin = self
            .loaded
            .as_ref()
            .map_or([0.0; 3], |l| l.summary.origin_mm);
        let project = |point: [f64; 3]| crate::grid::project(point, rect, view, origin);
        let Some(at) = project(ref_pt) else {
            return;
        };
        let painter = ui.painter_at(rect);
        let accent = egui::Color32::from_rgb(0xFF, 0xB3, 0x00);
        let stroke = egui::Stroke::new(1.8, accent);
        painter.rect_stroke(
            egui::Rect::from_center_size(at, egui::vec2(10.0, 10.0)),
            1,
            stroke,
            egui::StrokeKind::Inside,
        );
        painter.line_segment(
            [at - egui::vec2(8.0, 0.0), at + egui::vec2(8.0, 0.0)],
            stroke,
        );
        painter.line_segment(
            [at - egui::vec2(0.0, 8.0), at + egui::vec2(0.0, 8.0)],
            stroke,
        );
        painter.text(
            at + egui::vec2(10.0, 10.0),
            egui::Align2::LEFT_TOP,
            "Ref (Ctrl)",
            egui::FontId::proportional(11.0),
            accent,
        );
        if let Some(target) = hover.and_then(|point| {
            self.flat_pick_plane().map_or(Some(point), |plane| {
                point_at_plane_depth(plane, point, 0.0).ok()
            })
        }) && let Some(target_px) = project(target)
        {
            if self.paint_axis_dimension(&painter, [at, target_px], ref_pt, target) {
                return;
            }
            painter.add(egui::Shape::dashed_line(
                &[at, target_px],
                egui::Stroke::new(1.5, accent),
                5.0,
                4.0,
            ));
            let dx = target[0] - ref_pt[0];
            let dy = target[1] - ref_pt[1];
            let dz = target[2] - ref_pt[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist > 1e-3 {
                let mid = egui::pos2(
                    (at.x + target_px.x) * 0.5,
                    (at.y + target_px.y) * 0.5 - 10.0,
                );
                painter.text(
                    mid,
                    egui::Align2::CENTER_BOTTOM,
                    format!("{dist:.0} mm"),
                    egui::FontId::proportional(11.0),
                    accent,
                );
            }
        }
    }

    pub(super) fn paint_distance_entry(&self, ui: &egui::Ui, rect: egui::Rect) {
        if !self.distance_input.is_empty()
            && let Some(pos) = ui.ctx().pointer_hover_pos()
        {
            let palette = crate::theme::Palette::current(ui);
            let painter = ui.painter_at(rect);
            let label = painter.layout_no_wrap(
                format!("{} mm  Enter", self.distance_input),
                egui::FontId::proportional(14.0),
                palette.link,
            );
            let size = label.size() + egui::vec2(12.0, 8.0);
            let anchor = pos + egui::vec2(14.0, 18.0);
            let anchor = egui::pos2(
                anchor.x.min(rect.right() - size.x).max(rect.left()),
                anchor.y.min(rect.bottom() - size.y).max(rect.top()),
            );
            painter.rect_filled(egui::Rect::from_min_size(anchor, size), 3, palette.head);
            painter.galley(anchor + egui::vec2(6.0, 4.0), label, palette.link);
        }
    }

    /// Bottom action bar for `Bench::Plate | Bench::Beam | Bench::Column | Bench::Brace`.
    pub(super) fn creation_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.tools.busy() || self.other_command_running();
        let (primary, enabled) = match self.tools.active {
            ToolKind::Plate if !self.tools.plate.by_size => {
                ("Finish plate", self.plate_draft.points().len() >= 3)
            }
            ToolKind::Plate => ("Create plate", true),
            ToolKind::Member => ("Create member", true),
        };
        let done = crate::kit::actions(ui, primary, !busy && enabled, "Cancel", busy);
        if done.primary {
            match self.tools.active {
                ToolKind::Plate if !self.tools.plate.by_size => self.finish_plate(),
                _ => self.create_from_form(),
            }
        }
        if done.cancel {
            self.tools.cancel();
            self.set_bench(Bench::Select);
            self.tool_note = None;
        }
    }

    pub(super) fn tools_panel(&mut self, ui: &mut egui::Ui) {
        let busy = self.tools.busy() || self.other_command_running();
        ui.add_enabled_ui(!busy, |ui| {
            match self.tools.active {
                ToolKind::Plate => {
                    crate::kit::type_header(ui, crate::theme::Icon::Plate, "Plate", |ui| {
                        preset_combo(ui, &mut self.tools)
                    });
                    crate::kit::section(ui, "plate", "Part", true, |ui| {
                        field(ui, "Name", &mut self.tools.plate.name);
                        super::class_field(ui, &mut self.tools.plate.class);
                        field(ui, "Thickness, mm", &mut self.tools.plate.thickness);
                        token_combo(
                            ui,
                            "plate-thickness-side",
                            "Thickness from",
                            &mut self.tools.plate.thickness_side,
                            THICKNESS_SIDES,
                        );
                        choice_combo(
                            ui,
                            "plate-material",
                            "Material",
                            &mut self.tools.plate.material,
                            &self.tools.definitions.materials,
                            false,
                        );
                    });
                    crate::kit::section(ui, "plate", "Numbering series", false, |ui| {
                        field(ui, "Part prefix", &mut self.numbering.plate_prefix);
                        field(ui, "Start number", &mut self.numbering.plate_start);
                    });
                    crate::kit::section(ui, "plate", "Placement", true, |ui| {
                        crate::kit::prop_choice(
                            ui,
                            "plate-mode",
                            "Shape",
                            &mut self.tools.plate.by_size,
                            &[(false, "By contour"), (true, "By size")],
                        );
                        if self.tools.plate.by_size {
                            field(ui, "Width, mm", &mut self.tools.plate.width);
                            field(ui, "Length, mm", &mut self.tools.plate.length);
                        } else {
                            ui.checkbox(&mut self.selection.orthogonal, "Orthogonal X/Y/Z (O)");
                            ui.label(format!("{} vertices", self.plate_draft.points().len()));
                            // Wrapped: three actions exceed the panel's width, and an unwrapped row
                            // would squeeze the last button into a letter-per-line column.
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(
                                        self.plate_draft.points().len() >= 3,
                                        egui::Button::new("Finish plate"),
                                    )
                                    .clicked()
                                {
                                    self.finish_plate();
                                }
                                if ui
                                    .add_enabled(
                                        !self.plate_draft.points().is_empty(),
                                        egui::Button::new("Remove last point"),
                                    )
                                    .clicked()
                                {
                                    self.plate_draft.back();
                                }
                                if ui
                                    .add_enabled(
                                        self.plate_draft.points().len() >= 3,
                                        egui::Button::new("Reverse direction"),
                                    )
                                    .clicked()
                                {
                                    self.plate_draft.reverse();
                                }
                            });
                            crate::kit::fold(
                                ui,
                                "plate",
                                "Precise point · work-plane mm",
                                false,
                                |ui| {
                                    for (axis, text) in
                                        ["X", "Y"].into_iter().zip(&mut self.plate_input)
                                    {
                                        field(ui, axis, text);
                                    }
                                    if ui.button("Add point").clicked() {
                                        let numbers =
                                            self.plate_input.clone().map(|s| s.parse::<f64>().ok());
                                        if let [Some(x), Some(y)] = numbers {
                                            let point =
                                                self.tools.plane.map_or(Ok([x, y, 0.0]), |plane| {
                                                    plane.to_world([x, y, 0.0])
                                                });
                                            match point {
                                                Ok(point) => {
                                                    if let Err(e) = self.plate_draft.push(point) {
                                                        self.tool_note = Some(Err(e.to_string()));
                                                    }
                                                }
                                                Err(e) => {
                                                    self.tool_note = Some(Err(e.message.into()))
                                                }
                                            }
                                        } else {
                                            self.tool_note = Some(Err(
                                                "Enter finite X and Y coordinates.".into(),
                                            ));
                                        }
                                    }
                                },
                            );
                        }
                    });
                }
                ToolKind::Member => {
                    let column = self.bench == Bench::Column;
                    let brace = self.bench == Bench::Brace;
                    let (icon, kind) = if column {
                        (crate::theme::Icon::Column, "Column")
                    } else if brace {
                        (crate::theme::Icon::Brace, "Brace")
                    } else {
                        (crate::theme::Icon::Beam, "Beam")
                    };
                    crate::kit::type_header(ui, icon, kind, |ui| preset_combo(ui, &mut self.tools));
                    crate::kit::section(ui, "member", "Part", true, |ui| {
                        field(ui, "Name", &mut self.tools.member.name);
                        super::class_field(ui, &mut self.tools.member.class);
                        if super::profile_row(
                            ui,
                            "member-profile",
                            &mut self.tools.member.profile,
                            &self.tools.definitions.profiles,
                            true,
                        ) {
                            self.open_profile_catalog(
                                super::profile_catalog::ProfileTarget::MemberTool,
                            );
                        }
                        choice_combo(
                            ui,
                            "member-material",
                            "Material",
                            &mut self.tools.member.material,
                            &self.tools.definitions.materials,
                            false,
                        );
                        if column {
                            let levels: Vec<crate::tools::Choice> =
                                crate::levels::sorted(&self.tools.definitions.levels)
                                    .into_iter()
                                    .map(|l| crate::tools::Choice {
                                        label: format!(
                                            "{} · {} mm",
                                            l.name,
                                            crate::edit::mm_text(l.elevation_mm)
                                        ),
                                        digest: l.id.clone(),
                                        rect_mm: None,
                                    })
                                    .collect();
                            field(ui, "Height, mm", &mut self.tools.member.height);
                            choice_combo(
                                ui,
                                "column-top-level",
                                "Top level",
                                &mut self.tools.member.top_level,
                                &levels,
                                false,
                            );
                        }
                    });
                    crate::kit::section(ui, "member", "Numbering series", false, |ui| {
                        if column {
                            field(ui, "Part prefix", &mut self.numbering.column_prefix);
                            field(ui, "Start number", &mut self.numbering.column_start);
                        } else {
                            field(ui, "Part prefix", &mut self.numbering.beam_prefix);
                            field(ui, "Start number", &mut self.numbering.beam_start);
                        }
                    });
                    crate::kit::section(ui, "member", "Position", true, |ui| {
                        let member = &mut self.tools.member;
                        field(ui, "Rotation, °", &mut member.roll);
                        token_combo(
                            ui,
                            "member-plane",
                            "On plane",
                            &mut member.plane,
                            &[("left", "Left"), ("centre", "Middle"), ("right", "Right")],
                        );
                        field(ui, "On plane offset, mm", &mut member.plane_offset);
                        token_combo(
                            ui,
                            "member-depth",
                            "At depth",
                            &mut member.depth,
                            &[("front", "Front"), ("centre", "Middle"), ("back", "Behind")],
                        );
                        field(ui, "At depth offset, mm", &mut member.depth_offset);
                        field(ui, "Start offset, mm", &mut member.start_offset);
                        field(ui, "End offset, mm", &mut member.end_offset);
                    });
                    crate::kit::section(ui, "member", "Placement", true, |ui| {
                        if ui.button("Pick new points").clicked() {
                            self.beam.reset();
                            self.beam_mode = true;
                            self.beam_hover = None;
                            self.distance_input.clear();
                            self.distance_aim = None;
                            self.clear_ghost();
                        }
                        if self.tools.definitions.profiles.is_empty()
                            && ui.button("Open Profile Catalogue…").clicked()
                        {
                            self.open_profile_catalog(
                                super::profile_catalog::ProfileTarget::MemberTool,
                            );
                        }
                        crate::kit::fold(ui, "member", "Precise placement", false, |ui| {
                            for (label, point) in [
                                ("Start (mm)", &mut self.tools.member.start),
                                ("End (mm)", &mut self.tools.member.end),
                            ] {
                                ui.label(label);
                                super::point_fields(ui, point);
                            }
                            field(ui, "Start expression", &mut self.tools.member.start_input);
                            field(ui, "End expression", &mut self.tools.member.end_input);
                        });
                    });
                }
            }
            // The form draws its own "Work plane" section; wrapping it again nested one
            // collapsible inside another of the same name.
            match self.plane_form.show(ui) {
                Ok(Some(crate::work_plane::Action::Apply(plane))) => {
                    self.install_plane(Some(plane))
                }
                Ok(Some(crate::work_plane::Action::Clear)) => self.install_plane(None),
                Ok(Some(crate::work_plane::Action::PickFace)) => {
                    self.install_plane(self.tools.plane);
                    self.plane_pick = true;
                }
                Err(error) => self.tool_note = Some(Err(error.to_string())),
                _ => {}
            }
        });
        // Its outcome is told in the status bar (`App::status_note`).
    }
}

#[cfg(test)]
mod tests {
    use super::guide_edge_on;

    #[test]
    fn elevation_move_snaps_perpendicular_and_at_any_point_on_the_plate_edge() {
        use beamcraft_engine::query::pick::SnapKind;
        use beamcraft_engine::work_plane::WorkPlane;

        let mut app = crate::app::tests::headless().expect("a graphics adapter is required");
        let store = app
            .source
            .config_dir
            .as_ref()
            .unwrap()
            .join("elevation-snaps");
        std::fs::create_dir(&store).unwrap();
        let cli = crate::app::tests::workspace_cli();
        let output = std::process::Command::new(&cli)
            .args([
                "create-plate",
                "--width",
                "100",
                "--length",
                "100",
                "--thickness",
                "10",
                "--translation",
                "0,120,0",
                "--store",
            ])
            .arg(&store)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let reload = crate::source::refresh_store(&store, &crate::source::Known::default(), None);
        crate::app::tests::deliver(&mut app, reload);
        let plane = WorkPlane::parallel("xz", 0.0).unwrap();
        let origin = app.view_origin();
        let pane = app.views.active_pane_mut().unwrap();
        pane.camera = crate::camera::Camera::aligned_to(plane, origin, 240.0, 600.0).unwrap();
        pane.body = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(600.0));
        app.ctrl_reference = Some([37.0, 20.0, 100.0]);
        for kind in SnapKind::ALL {
            app.selection
                .set_snap(kind, kind == SnapKind::Perpendicular);
        }

        let ray_at = |x| crate::edit::Ray {
            origin: [x, -500.0, 11.5],
            direction: [0.0, 1.0, 0.0],
        };
        app.selection.snap_nearest = false;
        assert_eq!(
            app.creation_hit(ray_at(38.0), false).unwrap(),
            ([37.0, 20.0, 10.0], Some(SnapKind::Perpendicular)),
        );

        app.selection.set_snap(SnapKind::Perpendicular, false);
        app.selection.set_snap(SnapKind::Edge, true);
        app.selection.snap_nearest = true;
        let (point, kind) = app.creation_hit(ray_at(61.25), false).unwrap();
        assert_eq!(kind, Some(SnapKind::Edge));
        assert!((point[0] - 61.25).abs() < 1e-6, "{point:?}");
        assert_eq!([point[1], point[2]], [20.0, 10.0]);

        app.selection.snap_nearest = false;
        assert_eq!(app.creation_hit(ray_at(61.25), false).unwrap().1, None);

        app.ctrl_reference = None;
        app.plate_mode = true;
        app.tools.plate.by_size = false;
        app.tools.plane = Some(WorkPlane::parallel("xz", 70.0).unwrap());
        app.plate_draft.push([0.0, 0.0, 50.0]).unwrap();
        app.plate_draft.push([100.0, 0.0, 50.0]).unwrap();
        app.selection.snap_nearest = true;
        let (target, marker) = app.creation_hit(ray_at(61.25), true).unwrap();
        assert_eq!(marker, Some(SnapKind::Edge));
        assert!((target[0] - 61.25).abs() < 1e-6);
        assert_eq!([target[1], target[2]], [0.0, 10.0]);
        let pane = app.views.active_pane().unwrap();
        let view = pane.camera.view(pane.target.aspect()).unwrap();
        let rect = pane.body;
        app.plate_hover = Some(target);
        app.snap_hover = marker;
        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.paint_plate_draft(ui, rect, &view);
        });
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "On line")
        }));
        output.drop_without_applying_deltas();
        app.place_plate(ray_at(61.25));
        assert_eq!(app.plate_draft.points().last(), Some(&target));
    }

    #[test]
    fn flat_picks_stay_at_ground_level_or_in_the_saved_plan_or_section() {
        use beamcraft_engine::{query::pick::SnapKind, views::ModelView, work_plane::WorkPlane};
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = crate::app::tests::headless() else {
            return;
        };
        let old_work_plane = WorkPlane::parallel("xy", 2500.0).unwrap();
        app.tools.plane = Some(old_work_plane);
        app.views.active_pane_mut().unwrap().camera =
            crate::camera::Camera::aligned_to(old_work_plane, [0.0; 3], 8000.0, 8000.0).unwrap();
        let plan_ray = crate::edit::Ray {
            origin: [200.0, 300.0, 9000.0],
            direction: [0.0, 0.0, -1.0],
        };
        assert_eq!(
            app.creation_point(plan_ray, true).unwrap(),
            [200.0, 300.0, 0.0]
        );
        app.ctrl_reference = Some([100.0, 100.0, 0.0]);
        app.selection.orthogonal = true;
        assert_eq!(
            app.constrain_creation(
                [200.0, 300.0, 2500.0],
                Some(SnapKind::Vertex),
                plan_ray,
                true
            )
            .unwrap()
            .0,
            [100.0, 300.0, 0.0]
        );
        app.ctrl_reference = None;
        app.selection.orthogonal = false;
        for (index, plane, ray, expected) in [
            (
                1,
                WorkPlane::parallel("xy", 4000.0).unwrap(),
                plan_ray,
                [200.0, 300.0, 4000.0],
            ),
            (
                2,
                WorkPlane::parallel("xz", 1800.0).unwrap(),
                crate::edit::Ray {
                    origin: [200.0, 9000.0, 500.0],
                    direction: [0.0, -1.0, 0.0],
                },
                [200.0, 1800.0, 500.0],
            ),
        ] {
            let id = Uuid7::parse(&format!("019a7bf0-0000-7000-8000-00000000000{index}")).unwrap();
            let model_view = ModelView::new(id, &format!("Flat view {index}"), plane, 8000.0);
            app.views.book.insert(model_view.clone()).unwrap();
            let pane = app.views.active_pane_mut().unwrap();
            pane.set_view(Some(&model_view));
            pane.camera =
                crate::camera::Camera::aligned_to(plane, [0.0; 3], 8000.0, 8000.0).unwrap();
            assert_eq!(app.creation_point(ray, true).unwrap(), expected);
            assert_eq!(app.creation_point(ray, false).unwrap(), expected);
        }
    }

    #[test]
    fn placement_guides_show_work_plane_displacement_in_a_section() {
        use beamcraft_engine::{views::ModelView, work_plane::WorkPlane};
        use beamcraft_model::id::Uuid7;

        let Some(mut app) = crate::app::tests::headless() else {
            return;
        };
        let origin = [10.0, 20.0, 5.0];
        // The section installs its plane for picking; the axes stay those of the work plane.
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000009").unwrap();
        let section = WorkPlane::vertical(origin, [110.0, 120.0, 5.0]).unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Section", section, 5000.0))
            .unwrap();
        app.open_pane(Some(id));
        assert_eq!(app.tools.plane, Some(section));
        app.selection.orthogonal = true;
        let ctx = egui::Context::default();
        for (target, expected) in [
            ([10.0, 20.0, 212.2], "Z +207.2 mm"),
            ([40.0, 50.0, 5.0], "X +30.0 · Y +30.0 mm"),
        ] {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(app.paint_axis_dimension(
                    ui.painter(),
                    [egui::pos2(100.0, 200.0), egui::pos2(200.0, 100.0)],
                    origin,
                    target,
                ));
            });
            let shown = output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == expected)
            });
            output.drop_without_applying_deltas();
            assert!(shown, "expected {expected}");
        }
    }

    #[test]
    fn a_grid_guide_is_a_line_only_when_seen_edge_on() {
        // Grid line "1" runs along Y; grid line "A" runs along X.
        let along_y = ([0.0, 0.0], [0.0, 20000.0]);
        let along_x = ([0.0, 0.0], [18000.0, 0.0]);
        let plan = [0.0, 0.0, -1.0];
        let elevation_along_x = [-1.0, 0.0, 0.0];
        assert!(guide_edge_on(plan, along_y.0, along_y.1), "a plan");
        assert!(guide_edge_on(plan, along_x.0, along_x.1), "a plan");
        // Looking along X: line "A" is edge-on, line "1" fills the view face-on.
        assert!(guide_edge_on(elevation_along_x, along_x.0, along_x.1));
        assert!(!guide_edge_on(elevation_along_x, along_y.0, along_y.1));
        // An oblique 3D view sees no guide edge-on.
        assert!(!guide_edge_on([-0.5, -0.5, -0.7], along_y.0, along_y.1));
        assert!(
            !guide_edge_on(plan, [1.0, 1.0], [1.0, 1.0]),
            "a point is no guide"
        );
    }
}
