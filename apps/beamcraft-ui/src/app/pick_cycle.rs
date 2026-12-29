// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Choosing what a click selects, and the cut records of parts (Apibim-com/BeamCraft#851):
//! - Tab over a resting pointer steps through everything under it, nearest first: the cut
//!   or hole whose face is hit, the part, then the parts behind; Shift+Tab steps back. The one
//!   offered is outlined in the view and named beside the pointer. A click selects it; moving
//!   the pointer starts again from the nearest. The tools whose click takes a part (welds,
//!   bolts, assemblies, cuts, fits, passes) offer parts the same way.
//! - Every cut, fitting, chamfer and hole of a part has a small mark on its face, like the
//!   centre marks of hole groups. Clicking a mark selects that record. The marks are a view
//!   setting that can be turned off; they never change the model.
//! - A selected record shows in the properties panel, where it can be removed, through the same
//!   commands as the CLI.
//! - A selected plane record is changed in the view: an arrow towards the removed side moves it,
//!   two arcs turn it about the middle of its face, and the double triangle behind the arrow
//!   changes the removed side. A drag shows the new plane and its release is one `update-cut`.

use super::App;
use crate::command;
use crate::edit::Ray;
use crate::tools::ToolError;
use beamcraft_commands::part_view::Fabrication;
use beamcraft_commands::worker::{CuttingPlane, FabricatePart, FabricationEdit, fabricate_part_at};
use beamcraft_engine::ElementId;
use beamcraft_engine::view_clipping::ClipPlane;
use beamcraft_engine::views::{PickCandidate, RecordKind};
use beamcraft_host::control::Cancellation;
use beamcraft_model::id::OpId;
use std::sync::mpsc::channel;
use steel::model::command::KeepSide;

/// How far the pointer may drift before a Tab cycle starts over, in points.
const STILL: f32 = 8.0;
/// Pointer distance that hits a record mark, in points.
const MARK_RADIUS: f32 = 7.0;

/// Length of a plane cut's arrow grip on screen, in points.
const ARROW: f32 = 42.0;

/// Radius of the arcs that turn a plane cut on screen, in points.
const ARC: f32 = 58.0;
/// Distance of the side switch behind the mark, in points.
const SWITCH: f32 = 24.0;
/// Pointer distance that hits a turning handle or the side switch, in points.
const HANDLE: f32 = 9.0;
/// Where the handle of an arc sits, in degrees from the arrow.
const REST: f64 = 45.0;

/// What a drag of the selected plane cut does, and how far it is now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CutDrag {
    /// Moves it along the arrow, from a screen point.
    Move { from: egui::Pos2, distance_mm: f64 },
    /// Turns it about one of its two axes; `at` is where the pointer is on the arc, in degrees.
    Turn { axis: usize, at: f64, degrees: f64 },
}

/// A plane cut in the world: a point of its face, the unit normal towards the removed side and
/// the two directions in the plane it turns about.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CutFrame {
    centre: [f64; 3],
    normal: [f64; 3],
    axes: [[f64; 3]; 2],
}

/// The handles of the selected plane record on screen.
struct CutGrip {
    frame: CutFrame,
    at: egui::Pos2,
    /// The screen movement of one millimetre along the arrow, `None` when it points along the
    /// view.
    per_mm: Option<egui::Vec2>,
    /// Radius of the arcs in the model.
    radius_mm: f64,
    /// Orientation of the part.
    rotation: [f64; 4],
    record: Fabrication,
}

fn cross([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]) -> [f64; 3] {
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn unit(v: [f64; 3]) -> Option<[f64; 3]> {
    let length = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    (length.is_finite() && length > 1e-12).then(|| v.map(|x| x / length))
}

fn moved([x, y, z]: [f64; 3], [dx, dy, dz]: [f64; 3], by: f64) -> [f64; 3] {
    [x + dx * by, y + dy * by, z + dz * by]
}

impl CutFrame {
    /// The frame of a plane in a part with this orientation. It turns about the direction in the
    /// plane nearest to an axis of the part, which for a chamfer is its edge, and across it.
    fn new(centre: [f64; 3], normal: [f64; 3], rotation: [f64; 4]) -> Option<Self> {
        use beamcraft_engine::solid::rotate_vector;
        let normal = unit(normal)?;
        let dot = |a: [f64; 3]| a.iter().zip(normal).map(|(a, n)| a * n).sum::<f64>();
        let axis = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            .map(|axis| rotate_vector(axis, rotation))
            .into_iter()
            .min_by(|a, b| dot(*a).abs().total_cmp(&dot(*b).abs()))?;
        let first = unit(moved(axis, normal, -dot(axis)))?;
        Some(Self {
            centre,
            normal,
            axes: [first, cross(normal, first)],
        })
    }

    /// The direction `degrees` away from the normal, turning about one of the axes.
    fn turned(&self, axis: usize, degrees: f64) -> [f64; 3] {
        let axis = self.axes.get(axis).copied().unwrap_or_default();
        let (sin, cos) = degrees.to_radians().sin_cos();
        moved(self.normal.map(|x| x * cos), cross(axis, self.normal), sin)
    }

    /// The frame a drag makes of this one.
    fn dragged(&self, drag: CutDrag) -> Self {
        match drag {
            CutDrag::Move { distance_mm, .. } => Self {
                centre: moved(self.centre, self.normal, distance_mm),
                ..*self
            },
            CutDrag::Turn { axis, degrees, .. } => {
                let normal = self.turned(axis, degrees);
                let mut axes = self.axes;
                if let Some(other) = axes.get_mut(1 - axis.min(1)) {
                    let kept = self.axes.get(axis).copied().unwrap_or_default();
                    // The first axis, the second and the normal stay right-handed.
                    *other = if axis == 0 {
                        cross(normal, kept)
                    } else {
                        cross(kept, normal)
                    };
                }
                Self {
                    normal,
                    axes,
                    ..*self
                }
            }
        }
    }
}

/// The candidates under a resting pointer and the one Tab offers now.
pub(crate) struct PickCycle {
    pos: egui::Pos2,
    pub(super) candidates: Vec<PickCandidate>,
    index: usize,
    /// The outline of the offered part, in model millimetres.
    edges: Vec<[[f64; 3]; 2]>,
}

/// The record marks of one loaded snapshot, computed once per snapshot.
#[derive(Default)]
pub(crate) struct RecordMarks {
    /// The snapshot the marks were computed from (pointer identity).
    from: usize,
    marks: Vec<(ElementId, RecordKind, u16, [f64; 3])>,
}

/// The record panel's edit fields for a selected record.
#[derive(Default)]
pub(crate) struct RecordForm {
    /// The record the fields were loaded from: (part, kind, ordinal).
    of: Option<(ElementId, RecordKind, u16)>,
    /// The fields of a chamfer along an edge.
    edge: super::fit_panel::EdgeForm,
}

/// The plain name of a record kind for the window.
fn record_label(kind: &str) -> &'static str {
    match kind {
        "plane" => "Cut",
        "hole" => "Hole",
        "polygon_cut" => "Polygon cut",
        "part_cut" => "Part cut",
        "chamfer" => "Chamfer",
        "groove" => "Weld groove",
        _ => "Cut",
    }
}

impl App {
    /// Recomputes the record marks when the snapshot on screen changed.
    pub(super) fn refresh_record_marks(&mut self) {
        let Some(loaded) = &self.loaded else {
            self.record_marks = RecordMarks::default();
            return;
        };
        let key = std::sync::Arc::as_ptr(&loaded.snapshot) as usize;
        if self.record_marks.from == key {
            return;
        }
        let snapshot = &loaded.snapshot;
        let marks = snapshot
            .elements()
            .iter()
            .flat_map(|element| {
                beamcraft_engine::views::record_marks(snapshot, &element.id)
                    .into_iter()
                    .map(|(kind, ordinal, at)| (element.id, kind, ordinal, at))
            })
            .collect();
        self.record_marks = RecordMarks { from: key, marks };
        self.select_new_chamfer();
    }

    /// How many plane cuts the shown model has on a part.
    pub(super) fn cuts_of(&self, part: ElementId) -> usize {
        let on_part = |(p, kind, ..): &&(ElementId, RecordKind, u16, [f64; 3])| {
            *p == part && *kind == RecordKind::Plane
        };
        self.record_marks.marks.iter().filter(on_part).count()
    }

    /// Selects the end chamfer just made, so that its handles are at hand.
    fn select_new_chamfer(&mut self) {
        let Some((part, had)) = self.fit.chamfered else {
            return;
        };
        if self.cuts_of(part) <= had {
            return;
        }
        self.fit.chamfered = None;
        let last = self
            .record_marks
            .marks
            .iter()
            .filter(|(p, kind, ..)| *p == part && *kind == RecordKind::Plane)
            .map(|(.., ordinal, _)| *ordinal)
            .max();
        self.set_bench(super::workbench::Bench::Select);
        self.editor.select_id(part.to_string());
        self.refresh_selection();
        self.picked_record = last.map(|ordinal| (part, RecordKind::Plane, ordinal));
    }

    /// Whether a record is the one selected now.
    fn is_picked(&self, part: ElementId, kind: RecordKind, ordinal: u16) -> bool {
        self.picked_record == Some((part, kind, ordinal))
    }

    /// Draws a small diamond on each record of the parts the view shows.
    pub(super) fn paint_record_marks(
        &self,
        painter: &egui::Painter,
        rect: egui::Rect,
        view: &crate::camera::View,
        origin: [f64; 3],
        planes: &[ClipPlane],
        palette: crate::theme::Palette,
    ) {
        if !self.show_cuts {
            return;
        }
        let offered = self
            .pick_cycle
            .as_ref()
            .and_then(|c| c.candidates.get(c.index).copied());
        for &(part, kind, ordinal, at) in &self.record_marks.marks {
            if !planes.iter().all(|plane| plane.distance(at) >= 0.0) {
                continue;
            }
            let Some(screen) = crate::grid::project(at, rect, view, origin) else {
                continue;
            };
            let strong = self.is_picked(part, kind, ordinal)
                || offered
                    == Some(PickCandidate::Record {
                        part,
                        kind,
                        ordinal,
                    });
            let (size, width, alpha) = if strong {
                (6.0, 2.0, 255)
            } else {
                (4.0, 1.25, 175)
            };
            let colour = egui::Color32::from_rgba_unmultiplied(
                palette.link.r(),
                palette.link.g(),
                palette.link.b(),
                alpha,
            );
            let points = vec![
                screen + egui::vec2(0.0, -size),
                screen + egui::vec2(size, 0.0),
                screen + egui::vec2(0.0, size),
                screen + egui::vec2(-size, 0.0),
            ];
            painter.add(egui::Shape::closed_line(
                points,
                egui::Stroke::new(width, colour),
            ));
        }
    }

    /// The record mark under the pointer, nearest to it.
    pub(super) fn hit_record_mark(
        &self,
        rect: egui::Rect,
        view: &crate::camera::View,
        pointer: egui::Pos2,
    ) -> Option<(ElementId, RecordKind, u16)> {
        if !self.show_cuts {
            return None;
        }
        let origin = self.view_origin();
        let mut best: Option<(f32, (ElementId, RecordKind, u16))> = None;
        for &(part, kind, ordinal, at) in &self.record_marks.marks {
            let Some(screen) = crate::grid::project(at, rect, view, origin) else {
                continue;
            };
            let distance = screen.distance(pointer);
            if distance <= MARK_RADIUS && best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, (part, kind, ordinal)));
            }
        }
        best.map(|(_, record)| record)
    }

    /// The handles of the selected plane record, `None` when no plane record is selected or its
    /// mark is off screen.
    fn cut_grip(&self, rect: egui::Rect, view: &crate::camera::View) -> Option<CutGrip> {
        if !self.show_cuts {
            return None;
        }
        let (part, kind, ordinal) = self.picked_record?;
        let record = self.picked_fabrication()?;
        let (_, normal, keep_positive) = record.plane?;
        let centre = self
            .record_marks
            .marks
            .iter()
            .find(|(p, k, o, _)| *p == part && *k == kind && *o == ordinal)
            .map(|m| m.3)?;
        let rotation = self
            .loaded
            .as_ref()?
            .snapshot
            .element(&part)?
            .orientation_xyzw;
        let world = beamcraft_engine::solid::rotate_vector(normal, rotation);
        let removed = if keep_positive {
            world.map(|x| -x)
        } else {
            world
        };
        let frame = CutFrame::new(centre, removed, rotation)?;
        let origin = self.view_origin();
        let at = crate::grid::project(centre, rect, view, origin)?;
        let probe = 100.0;
        let step = |direction| {
            crate::grid::project(moved(centre, direction, probe), rect, view, origin)
                .map(|end| (end - at) / probe as f32)
        };
        let scale = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            .into_iter()
            .filter_map(step)
            .map(|v| v.length())
            .fold(0.0_f32, f32::max);
        (scale > 1e-4).then(|| CutGrip {
            frame,
            at,
            per_mm: step(frame.normal).filter(|v| v.length() > 0.05 * scale),
            radius_mm: f64::from(ARC / scale),
            rotation,
            record,
        })
    }

    /// A point of an arc on screen.
    fn arc_point(
        &self,
        grip: &CutGrip,
        frame: &CutFrame,
        axis: usize,
        degrees: f64,
        rect: egui::Rect,
        view: &crate::camera::View,
    ) -> Option<egui::Pos2> {
        let at = moved(frame.centre, frame.turned(axis, degrees), grip.radius_mm);
        crate::grid::project(at, rect, view, self.view_origin())
    }

    /// Where the side switch is on screen: behind the arrow.
    fn side_switch(grip: &CutGrip) -> egui::Pos2 {
        let back = grip
            .per_mm
            .map_or(egui::vec2(0.0, 1.0), |v| -v.normalized());
        grip.at + back * SWITCH
    }

    /// Draws the handles of the selected plane record, and the new plane during a drag.
    pub(super) fn paint_cut_grip(
        &self,
        painter: &egui::Painter,
        rect: egui::Rect,
        view: &crate::camera::View,
        palette: crate::theme::Palette,
    ) {
        let Some(grip) = self.cut_grip(rect, view) else {
            return;
        };
        let origin = self.view_origin();
        let colour = palette.link;
        let stroke = egui::Stroke::new(2.0, colour);
        let frame = self
            .cut_drag
            .map_or(grip.frame, |drag| grip.frame.dragged(drag));
        let project = |p| crate::grid::project(p, rect, view, origin);
        let Some(base) = project(frame.centre) else {
            return;
        };
        if self.cut_drag.is_some() {
            let red = egui::Color32::from_rgb(230, 70, 70);
            let [u, v] = frame.axes;
            let size = grip.radius_mm * 1.6;
            let corners: Option<Vec<_>> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .into_iter()
                .map(|(a, b)| project(moved(moved(frame.centre, u, a * size), v, b * size)))
                .collect();
            if let Some(corners) = corners {
                painter.add(egui::Shape::convex_polygon(
                    corners,
                    egui::Color32::from_rgba_unmultiplied(230, 70, 70, 50),
                    egui::Stroke::new(1.5, red),
                ));
            }
        }
        for axis in [0, 1] {
            let arc: Option<Vec<_>> = (4..=14)
                .map(|step| self.arc_point(&grip, &frame, axis, f64::from(step) * 5.0, rect, view))
                .collect();
            if let Some(arc) = arc {
                painter.add(egui::Shape::line(arc, stroke));
            }
            if let Some(handle) = self.arc_point(&grip, &frame, axis, REST, rect, view) {
                painter.circle(handle, 5.0, egui::Color32::WHITE, stroke);
            }
        }
        let ahead = project(moved(frame.centre, frame.normal, grip.radius_mm));
        if let Some(direction) = ahead
            .map(|ahead| ahead - base)
            .filter(|v| v.length() > 0.05 * ARC)
            .map(egui::Vec2::normalized)
        {
            let tip = base + direction * ARROW;
            let side = egui::vec2(-direction.y, direction.x);
            let head = |at: egui::Pos2, length: f32, width: f32| {
                egui::Shape::convex_polygon(
                    vec![
                        at + direction * length,
                        at + side * width,
                        at - side * width,
                    ],
                    colour,
                    egui::Stroke::NONE,
                )
            };
            painter.line_segment([base, tip], stroke);
            painter.add(head(tip, 8.0, 5.0));
        }
        if self.cut_drag.is_none() {
            // Two triangles back to back: the side switch.
            let at = Self::side_switch(&grip);
            let direction = grip
                .per_mm
                .map_or(egui::vec2(0.0, -1.0), egui::Vec2::normalized);
            let side = egui::vec2(-direction.y, direction.x) * 5.0;
            painter.circle(at, HANDLE, palette.head, egui::Stroke::new(1.0, colour));
            for way in [1.0, -1.0] {
                let foot = at + direction * way;
                painter.add(egui::Shape::convex_polygon(
                    vec![foot + direction * 5.0 * way, foot + side, foot - side],
                    colour,
                    egui::Stroke::NONE,
                ));
            }
        }
        let label = match self.cut_drag {
            Some(CutDrag::Move { distance_mm, .. }) => format!("{distance_mm:+.1} mm"),
            Some(CutDrag::Turn { degrees, .. }) => format!("{degrees:+.0}°"),
            None => return,
        };
        painter.text(
            base + egui::vec2(14.0, -14.0),
            egui::Align2::LEFT_BOTTOM,
            label,
            egui::FontId::proportional(12.5),
            palette.text,
        );
    }

    /// Takes the pointer for the handles of the selected plane record: a drag moves or turns the
    /// cut and the release saves it, a click on the side switch changes the removed side. `true`
    /// while a handle holds the pointer.
    pub(super) fn cut_grip_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &crate::camera::View,
    ) -> bool {
        let rect = response.rect;
        let Some(grip) = self.cut_grip(rect, view) else {
            self.cut_drag = None;
            return false;
        };
        let (pointer, pressed, fine) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.press_origin(),
                i.modifiers.shift,
            )
        });
        if response.clicked_by(egui::PointerButton::Primary)
            && pointer.is_some_and(|p| p.distance(Self::side_switch(&grip)) <= HANDLE)
        {
            self.flip_picked_cut(&grip.record);
            return true;
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(pos) = pressed
        {
            self.cut_drag = self.cut_drag_from(&grip, pos, rect, view);
        }
        let Some(mut drag) = self.cut_drag else {
            return false;
        };
        if let Some(pos) = pointer {
            match &mut drag {
                CutDrag::Move { from, distance_mm } => {
                    if let Some(per_mm) = grip.per_mm {
                        let distance = f64::from((pos - *from).dot(per_mm) / per_mm.length_sq());
                        // Whole millimetres, or tenths with Shift.
                        let step = if fine { 0.1 } else { 1.0 };
                        *distance_mm = (distance / step).round() * step;
                    }
                }
                CutDrag::Turn { axis, at, degrees } => {
                    // The nearest point of the circle, not far from the last one: on a circle
                    // seen from its edge two points lie under one another.
                    let nearest = (-40..=40)
                        .filter_map(|step| {
                            let angle = *at + f64::from(step);
                            let on_arc =
                                self.arc_point(&grip, &grip.frame, *axis, angle, rect, view)?;
                            Some((on_arc.distance(pos), angle))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0));
                    if let Some((_, angle)) = nearest {
                        *at = angle;
                    }
                    // Steps of five degrees, or single ones with Shift.
                    let step = if fine { 1.0 } else { 5.0 };
                    *degrees = ((*at - REST) / step).round() * step;
                }
            }
            self.cut_drag = Some(drag);
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            self.cut_drag = None;
            let changed = match drag {
                CutDrag::Move { distance_mm, .. } => distance_mm.abs() >= 0.05,
                CutDrag::Turn { degrees, .. } => degrees.abs() >= 0.5,
            };
            if changed {
                self.drag_picked_cut(&grip, drag);
            }
        }
        true
    }

    /// The drag a press at `pos` starts: the nearest turning handle, or the arrow.
    fn cut_drag_from(
        &self,
        grip: &CutGrip,
        pos: egui::Pos2,
        rect: egui::Rect,
        view: &crate::camera::View,
    ) -> Option<CutDrag> {
        let handle = [0, 1]
            .into_iter()
            .filter_map(|axis| {
                let at = self.arc_point(grip, &grip.frame, axis, REST, rect, view)?;
                Some((at.distance(pos), axis))
            })
            .filter(|(distance, _)| *distance <= HANDLE)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, axis)) = handle {
            return Some(CutDrag::Turn {
                axis,
                at: REST,
                degrees: 0.0,
            });
        }
        let direction = grip.per_mm?.normalized();
        let along = (pos - grip.at).dot(direction);
        let across = (pos - grip.at).dot(egui::vec2(-direction.y, direction.x));
        ((0.0..=ARROW + 12.0).contains(&along) && across.abs() <= 7.0).then_some(CutDrag::Move {
            from: pos,
            distance_mm: 0.0,
        })
    }

    /// Saves a finished drag of a plane record as one `update-cut`.
    fn drag_picked_cut(&mut self, grip: &CutGrip, drag: CutDrag) {
        let Some((point, normal, keep_positive)) = grip.record.plane else {
            return;
        };
        let [x, y, z, w] = grip.rotation;
        let local = |v| beamcraft_engine::solid::rotate_vector(v, [-x, -y, -z, w]);
        let frame = grip.frame.dragged(drag);
        let (point_mm, normal) = match drag {
            CutDrag::Move { distance_mm, .. } => {
                (moved(point, local(frame.normal), distance_mm), normal)
            }
            CutDrag::Turn { .. } => {
                let Some(placement) = self
                    .picked_record
                    .and_then(|(part, ..)| self.loaded.as_ref()?.snapshot.element(&part))
                    .map(|element| element.placement_mm)
                else {
                    return;
                };
                let removed = local(frame.normal);
                (
                    local(moved(frame.centre, placement, -1.0)),
                    if keep_positive {
                        removed.map(|x| -x)
                    } else {
                        removed
                    },
                )
            }
        };
        let done = match drag {
            CutDrag::Move { .. } => "Cut moved.",
            CutDrag::Turn { .. } => "Cut turned.",
        };
        self.change_picked_cut(&grip.record, point_mm, normal, keep_positive, done);
    }

    /// Removes the other side of a plane record instead.
    fn flip_picked_cut(&mut self, record: &Fabrication) {
        if let Some((point, normal, keep_positive)) = record.plane {
            self.change_picked_cut(record, point, normal, !keep_positive, "Cut side changed.");
        }
    }

    fn change_picked_cut(
        &mut self,
        record: &Fabrication,
        point_mm: [f64; 3],
        normal: [f64; 3],
        keep_positive: bool,
        done: &'static str,
    ) {
        if self.fit.busy() || self.other_command_running() {
            return;
        }
        self.record_form.of = self.picked_record;
        let edit = OpId::parse(&record.operation_id)
            .map_err(|error| error.to_string())
            .map(|operation_id| FabricationEdit::UpdateCut {
                operation_id,
                plane: CuttingPlane {
                    point_mm,
                    normal,
                    keep: if keep_positive {
                        KeepSide::Positive
                    } else {
                        KeepSide::Negative
                    },
                },
            });
        self.run_record_edit(edit, done);
    }

    /// What the handles of the selected cut do, for the status bar.
    pub(super) fn cut_grip_prompt(&self) -> Option<&'static str> {
        self.picked_fabrication()?.plane.map(|_| {
            "Drag the arrow to change the depth, an arc to change the angle. The double triangle \
             changes the side."
        })
    }

    /// Whether a click of the armed tool takes a part, so Tab offers the parts under the pointer.
    /// A chamfer reads the face the click lands on, not only the part.
    fn tool_takes_part(&self) -> bool {
        use super::fit_panel::CutMode;
        use super::workbench::Bench;
        match self.bench {
            Bench::Weld => !self.weld_picking_point(),
            Bench::Bolt => !self.bolt.parts_done && self.bolt.edit_target.is_none(),
            Bench::Assembly | Bench::Pass => true,
            Bench::Fit | Bench::Cut if self.line_tool().is_some() => self.fit_picking_parts(),
            Bench::Fit => true,
            Bench::Cut => self.fit.cut_mode != CutMode::Chamfer,
            _ => false,
        }
    }

    /// Whether Tab offers what a click would take: a part for the armed tool, or a selection.
    pub(super) fn tab_offers(&self) -> bool {
        use super::workbench::Bench;
        let selects = matches!(
            self.bench,
            Bench::Select
                | Bench::View
                | Bench::Levels
                | Bench::Move
                | Bench::Copy
                | Bench::Delete
                | Bench::Array
                | Bench::CutPlane
                | Bench::Colour
                | Bench::Numbering
                | Bench::Reference
        );
        (selects || self.tool_takes_part())
            && !self.plane_pick
            && self.views.picking.is_none()
            && self.grid_line.click.is_none()
            && self.two_point.is_none()
    }

    /// The window's switches with every class but the parts off.
    pub(super) fn parts_filter(&self) -> beamcraft_engine::query::pick::SelectionFilter {
        use beamcraft_engine::query::pick::SelectionClass;
        SelectionClass::ALL
            .into_iter()
            .filter(|class| *class != SelectionClass::Parts)
            .fold(self.selection.filter(), |filter, class| {
                filter.with(class, false)
            })
    }

    /// Hands the part Tab offered at `pos` to the tool that handles this click.
    pub(super) fn offer_to_tool(&mut self, pos: egui::Pos2) {
        self.tool_offer = None;
        if self.tool_takes_part() {
            self.tool_offer = self.take_cycled(pos).map(|offered| offered.part());
        }
    }

    /// The part Tab offered to the armed tool and where `ray` meets it, whatever lies over it.
    pub(super) fn offered_part(&self, ray: Ray) -> Option<(String, [f64; 3])> {
        use beamcraft_engine::query::pick::SelectionFilter;
        let id = self.tool_offer?;
        let snapshot = &self.loaded.as_ref()?.snapshot;
        let others = snapshot
            .elements()
            .iter()
            .map(|element| element.id)
            .filter(|other| *other != id)
            .collect();
        let hit = match self.views.active_view() {
            Some(view) => beamcraft_engine::views::pick_visible_except(
                snapshot,
                view,
                ray.origin,
                ray.direction,
                SelectionFilter::ALL,
                &others,
                self.cut.as_ref(),
                false,
            ),
            None => beamcraft_engine::views::pick_kept(
                snapshot,
                ray.origin,
                ray.direction,
                SelectionFilter::ALL,
                &others,
                self.cut.as_ref(),
                false,
            ),
        }
        .ok()??;
        Some((id.to_string(), hit.point_world_mm))
    }

    /// Tab over a resting pointer: offers the next candidate under it, or the one before.
    pub(super) fn cycle_pick(&mut self, pos: egui::Pos2, ray: Ray, back: bool) {
        let still = self
            .pick_cycle
            .as_ref()
            .is_some_and(|c| c.pos.distance(pos) <= STILL && !c.candidates.is_empty());
        if still {
            if let Some(cycle) = &mut self.pick_cycle {
                let count = cycle.candidates.len();
                let step = if back { count - 1 } else { 1 };
                cycle.index = (cycle.index + step) % count;
            }
        } else {
            let Some(loaded) = &self.loaded else {
                return;
            };
            let view = self.views.active_view();
            let mut hidden = view
                .and_then(|v| self.views.overlays.get(&v.id))
                .map(|o| o.overlay.hidden().clone())
                .unwrap_or_default();
            hidden.extend(self.unselectable(&loaded.snapshot));
            // A tool takes whole parts; a selection also takes connections and cut records.
            let for_tool = self.tool_takes_part();
            let filter = if for_tool {
                self.parts_filter()
            } else {
                self.selection.object_filter()
            };
            let candidates = beamcraft_engine::views::pick_candidates(
                &loaded.snapshot,
                view,
                ray.origin,
                ray.direction,
                filter,
                &hidden,
                self.cut.as_ref(),
                self.show_cuts && !for_tool,
            )
            .unwrap_or_default();
            // The first Tab moves past what a plain click would take.
            let index = match candidates.len() {
                0 | 1 => 0,
                count if back => count - 1,
                _ => 1,
            };
            self.pick_cycle = Some(PickCycle {
                pos,
                candidates,
                index,
                edges: Vec::new(),
            });
        }
        if let (Some(cycle), Some(loaded)) = (&mut self.pick_cycle, &self.loaded) {
            cycle.edges = cycle
                .candidates
                .get(cycle.index)
                .map(|offered| {
                    super::work_area::selection_edges(&loaded.snapshot, &offered.part().to_string())
                })
                .unwrap_or_default();
        }
    }

    /// The place of the offered candidate in the cycle and its name.
    pub(super) fn cycle_label(&self) -> Option<String> {
        let cycle = self.pick_cycle.as_ref()?;
        let offered = cycle.candidates.get(cycle.index)?;
        // Equal parts lie right under each other in a plan; the height tells them apart.
        let bottom = self
            .loaded
            .as_ref()
            .and_then(|l| l.snapshot.element_bounds(&offered.part()).ok())
            .map_or_else(String::new, |bounds| format!(", z {:.0}", bounds.min[2]));
        Some(format!(
            "{}/{}  {}{bottom}",
            cycle.index + 1,
            cycle.candidates.len(),
            self.candidate_name(offered),
        ))
    }

    /// Outlines what Tab offers and names it beside the pointer.
    pub(super) fn paint_cycle(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        view: &crate::camera::View,
        clip: Option<&beamcraft_engine::view_clipping::Clipping>,
    ) {
        let (Some(cycle), Some(label)) = (&self.pick_cycle, self.cycle_label()) else {
            return;
        };
        let painter = ui.painter_at(rect);
        let palette = crate::theme::Palette::current(ui);
        // Not the colour of the selection: the selected part may lie right over the offered one.
        super::draw_outline(
            &painter,
            rect,
            view,
            self.view_origin(),
            &cycle.edges,
            clip,
            palette.text,
        );
        let text = painter.layout_no_wrap(label, egui::FontId::proportional(12.0), palette.text);
        let size = text.size() + egui::vec2(12.0, 6.0);
        // Kept inside the pane, beside the pointer rather than under it.
        let room = (rect.max - size).max(rect.min);
        let at = (cycle.pos + egui::vec2(16.0, 16.0)).clamp(rect.min, room);
        let plate = egui::Rect::from_min_size(at, size);
        painter.rect_filled(plate, 3, palette.head);
        painter.rect_stroke(
            plate,
            3,
            egui::Stroke::new(1.0, crate::theme::BRAND),
            egui::StrokeKind::Inside,
        );
        painter.galley(at + egui::vec2(6.0, 3.0), text, palette.text);
    }

    /// Forgets the Tab cycle when the pointer has moved away from where it started.
    pub(super) fn drop_moved_cycle(&mut self, pos: Option<egui::Pos2>) {
        if self
            .pick_cycle
            .as_ref()
            .is_some_and(|c| pos.is_none_or(|p| c.pos.distance(p) > STILL))
        {
            self.pick_cycle = None;
        }
    }

    fn candidate_name(&self, candidate: &PickCandidate) -> String {
        // The engine has one kind for welds and bolts; the weld listing tells them apart.
        let part_name = |id: &ElementId| match self.weld.weld(*id) {
            Some(weld) => match weld.size_mm {
                Some(size) => format!("weld {}, {size} mm", weld.name),
                None => format!("weld {}, full penetration", weld.name),
            },
            None => self
                .loaded
                .as_ref()
                .and_then(|l| l.snapshot.element(id))
                .map_or_else(
                    || "part".to_owned(),
                    |e| match e.kind {
                        beamcraft_engine::ElementKind::Connection => "bolt group".to_owned(),
                        _ => self.part_label(&id.to_string()),
                    },
                ),
        };
        match candidate {
            PickCandidate::Part(id) => part_name(id),
            PickCandidate::Record {
                part,
                kind: RecordKind::Plane,
                ordinal,
            } => format!("cut {} of the {}", ordinal + 1, part_name(part)),
            PickCandidate::Record {
                part,
                kind: RecordKind::Through,
                ordinal,
            } => format!("hole or cut-out {} of the {}", ordinal + 1, part_name(part)),
        }
    }

    /// The candidate a click at `pos` takes from the Tab cycle, when one is offered there.
    pub(super) fn take_cycled(&mut self, pos: egui::Pos2) -> Option<PickCandidate> {
        let cycle = self.pick_cycle.take()?;
        (cycle.pos.distance(pos) <= STILL)
            .then(|| cycle.candidates.get(cycle.index).copied())
            .flatten()
    }

    /// Selects a candidate: its part, and for a record the record as well.
    pub(super) fn select_candidate(&mut self, candidate: PickCandidate, ray: Ray, toggle: bool) {
        self.forced_pick = Some(candidate.part().to_string());
        self.start_select_with_modifier(ray, toggle);
        self.picked_record = match candidate {
            PickCandidate::Record {
                part,
                kind,
                ordinal,
            } => Some((part, kind, ordinal)),
            PickCandidate::Part(_) => None,
        };
    }

    /// The record of the selected part the panel shows, when one is selected.
    fn picked_fabrication(&self) -> Option<Fabrication> {
        let (part, kind, ordinal) = self.picked_record?;
        let details = self.props.details()?;
        if details.id != part.to_string() {
            return None;
        }
        details
            .fabrication
            .iter()
            .find(|record| {
                record.ordinal == ordinal && record.is_cut() == (kind == RecordKind::Plane)
            })
            .cloned()
    }

    /// The record section at the top of the properties panel; `true` when it was drawn.
    pub(super) fn record_panel(&mut self, ui: &mut egui::Ui) -> bool {
        use crate::kit;
        let Some(record) = self.picked_fabrication() else {
            return false;
        };
        let Some(key) = self.picked_record else {
            return false;
        };
        if self.record_form.of != Some(key) {
            self.record_form = RecordForm {
                of: Some(key),
                ..RecordForm::default()
            };
            if let Some(chamfer) = &record.chamfer {
                self.record_form.edge = chamfer.into();
            }
        }
        let busy = self.fit.busy() || self.other_command_running();
        let title = record_label(&record.kind);
        let mut weld = None;
        kit::section(ui, "record", title, true, |ui| {
            if record.chamfer.is_some() {
                self.record_form.edge.rows(ui);
            }
            // A groove answers to its weld alone.
            if let Some(owner) = &record.weld {
                let name = ElementId::parse(owner)
                    .ok()
                    .and_then(|id| self.weld.weld(id))
                    .map_or_else(|| "Weld".to_owned(), |weld| weld.name.clone());
                if kit::prop_button(ui, "Made by", &name) {
                    weld = Some((owner.clone(), name));
                }
                return;
            }
            kit::prop_row(ui, "", |ui| {
                if record.plane.is_some()
                    && crate::theme::button(ui, crate::theme::Kind::Secondary, "Flip side", !busy)
                        .clicked()
                {
                    self.flip_picked_cut(&record);
                }
                if record.chamfer.is_some()
                    && crate::theme::button(ui, crate::theme::Kind::Primary, "Apply", !busy)
                        .clicked()
                {
                    self.update_picked_record(&record);
                }
                if crate::theme::button(ui, crate::theme::Kind::Secondary, "Remove", !busy)
                    .clicked()
                {
                    self.remove_picked_record(&record);
                }
            });
        });
        if let Some((id, name)) = weld {
            self.picked_record = None;
            self.select_weld(&id, &name);
        }
        true
    }

    fn update_picked_record(&mut self, record: &Fabrication) {
        let Some(chamfer) = &record.chamfer else {
            return;
        };
        let edit = self
            .record_form
            .edge
            .read(chamfer.points_mm, chamfer.first_face)
            .and_then(|chamfer| {
                Ok(FabricationEdit::UpdateChamfer {
                    operation_id: OpId::parse(&record.operation_id)
                        .map_err(|error| error.to_string())?,
                    chamfer,
                })
            });
        self.run_record_edit(edit, "Chamfer changed.");
    }

    fn remove_picked_record(&mut self, record: &Fabrication) {
        let edit = OpId::parse(&record.operation_id)
            .map_err(|error| error.to_string())
            .map(|id| {
                if record.is_cut() {
                    FabricationEdit::RemoveCut(id)
                } else {
                    FabricationEdit::RemoveHole(id)
                }
            });
        self.picked_record = None;
        self.run_record_edit(edit, "Removed.");
    }

    fn run_record_edit(&mut self, edit: Result<FabricationEdit, String>, done: &'static str) {
        let Some((part, ..)) = self.record_form.of else {
            return;
        };
        let edit = match edit {
            Ok(edit) => edit,
            Err(message) => {
                self.props_note = Some(Err(message));
                return;
            }
        };
        let request = FabricatePart {
            store: self.source.store.clone(),
            actor: self.source.actor.clone(),
            target: part,
            edit,
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-record-edit".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    fabricate_part_at(&worker, request, &control)?;
                    Ok::<_, ToolError>(done.to_owned())
                })();
                let _ = tx.send(result);
            });
        match spawned {
            // The record edit reports through the fit benches' job, which reloads the model.
            Ok(_) => self.fit.commit_job = Some(rx),
            Err(_) => self.props_note = Some(Err("The command could not be started.".into())),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_turns_about_its_edge_and_moves_towards_the_removed_side() {
        let near = |a: [f64; 3], b: [f64; 3]| {
            assert!(
                a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9),
                "{a:?} {b:?}"
            );
        };
        // A chamfer of the edge along Y at 45 degrees.
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let frame =
            CutFrame::new([100.0, 0.0, 10.0], [2.0, 0.0, 2.0], [0.0, 0.0, 0.0, 1.0]).unwrap();
        near(frame.normal, [half, 0.0, half]);
        near(frame.axes[0], [0.0, 1.0, 0.0]);
        let turn = |axis, degrees| CutDrag::Turn {
            axis,
            at: 0.0,
            degrees,
        };
        let turned = frame.dragged(turn(0, 45.0));
        near(turned.normal, [1.0, 0.0, 0.0]);
        near(turned.centre, frame.centre);
        for axis in [0, 1] {
            let made = frame.dragged(turn(axis, 30.0));
            near(made.axes[axis], frame.axes[axis]);
            near(cross(made.axes[0], made.axes[1]), made.normal);
            near(made.dragged(turn(axis, -30.0)).normal, frame.normal);
        }
        let moved = frame.dragged(CutDrag::Move {
            from: egui::Pos2::ZERO,
            distance_mm: 10.0,
        });
        near(moved.centre, [100.0 + 10.0 * half, 0.0, 10.0 + 10.0 * half]);
        assert!(CutFrame::new([0.0; 3], [0.0; 3], [0.0, 0.0, 0.0, 1.0]).is_none());
    }

    #[test]
    fn an_end_chamfer_is_selected_and_its_handles_change_it() {
        use super::super::fit_panel::Detail;
        use std::time::{Duration, Instant};
        let mut app = super::super::tests::headless().expect("a graphics adapter is required");
        let store = app.source.config_dir.as_ref().unwrap().join("chamfer");
        std::fs::create_dir(&store).unwrap();
        app.source.store = store.clone();
        let output = std::process::Command::new(super::super::tests::workspace_cli())
            .args(["create-plate", "--width", "500", "--length", "500"])
            .args(["--thickness", "10", "--translation", "1000,0,0", "--store"])
            .arg(&store)
            .output()
            .unwrap();
        assert!(output.status.success());
        fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !done(app) {
                assert!(
                    Instant::now() < deadline,
                    "timed out: {what}: {:?} {:?}",
                    app.fit.note,
                    app.props_note
                );
                app.poll_fit();
                app.poll_select();
                app.poll_reload();
                app.refresh_record_marks();
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        app.reload();
        wait(&mut app, "the model", |app| app.loaded.is_some());
        app.open_detail(Detail::ChamferEnd);
        // From above, near the edge at the far end of X.
        app.fit_click(Ray {
            origin: [1480.0, 200.0, 1000.0],
            direction: [0.0, 0.0, -1.0],
        });
        wait(&mut app, "the chamfer", |app| {
            app.picked_fabrication().is_some_and(|r| r.plane.is_some())
        });
        assert!(app.bench == super::super::workbench::Bench::Select);
        assert!(app.cut_grip_prompt().is_some());
        let removed = |app: &App| {
            let (point, normal, keep) = app.picked_fabrication().unwrap().plane.unwrap();
            (point, normal.map(|x| if keep { -x } else { x }))
        };
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        let (_, normal) = removed(&app);
        assert!(near(normal, [half, 0.0, half]), "{normal:?}");
        let grip = |app: &App| {
            let record = app.picked_fabrication().unwrap();
            let (part, ..) = app.picked_record.unwrap();
            let centre = app.record_marks.marks[0].3;
            assert_eq!(app.cuts_of(part), 1);
            CutGrip {
                frame: CutFrame::new(centre, removed(app).1, [0.0, 0.0, 0.0, 1.0]).unwrap(),
                at: egui::Pos2::ZERO,
                per_mm: None,
                radius_mm: 1.0,
                rotation: [0.0, 0.0, 0.0, 1.0],
                record,
            }
        };
        // Turned about the edge until it stands upright, through the middle of its face.
        let turned = grip(&app);
        let centre = turned.frame.centre;
        app.drag_picked_cut(
            &turned,
            CutDrag::Turn {
                axis: 0,
                at: REST,
                degrees: 45.0,
            },
        );
        wait(&mut app, "the turned cut", |app| {
            !app.fit.busy()
                && app.picked_fabrication().is_some()
                && near(removed(app).1, [1.0, 0.0, 0.0])
        });
        assert!((removed(&app).0[0] - (centre[0] - 1000.0)).abs() < 1e-6);
        // Moved 30 mm into the plate.
        let before = removed(&app).0;
        app.drag_picked_cut(
            &grip(&app),
            CutDrag::Move {
                from: egui::Pos2::ZERO,
                distance_mm: -30.0,
            },
        );
        wait(&mut app, "the moved cut", |app| {
            !app.fit.busy()
                && app.picked_fabrication().is_some()
                && (removed(app).0[0] - (before[0] - 30.0)).abs() < 1e-6
        });
        // The other side goes instead.
        let record = app.picked_fabrication().unwrap();
        app.flip_picked_cut(&record);
        wait(&mut app, "the other side", |app| {
            !app.fit.busy()
                && app.picked_fabrication().is_some()
                && near(removed(app).1, [-1.0, 0.0, 0.0])
        });
    }

    #[test]
    fn a_click_takes_what_tab_offered_only_where_it_was_offered() {
        let Some(mut app) = super::super::tests::headless() else {
            return;
        };
        let part = ElementId::parse("019a7bf0-0000-7000-8000-000000000001").unwrap();
        let record = PickCandidate::Record {
            part,
            kind: RecordKind::Plane,
            ordinal: 0,
        };
        let offer = |app: &mut App| {
            app.pick_cycle = Some(PickCycle {
                pos: egui::pos2(100.0, 100.0),
                candidates: vec![record, PickCandidate::Part(part)],
                index: 1,
                edges: Vec::new(),
            });
        };
        offer(&mut app);
        assert_eq!(
            app.take_cycled(egui::pos2(101.0, 100.0)),
            Some(PickCandidate::Part(part))
        );
        assert!(app.pick_cycle.is_none());
        offer(&mut app);
        assert_eq!(app.take_cycled(egui::pos2(140.0, 100.0)), None);
        offer(&mut app);
        app.drop_moved_cycle(Some(egui::pos2(102.0, 101.0)));
        assert!(app.pick_cycle.is_some());
        app.drop_moved_cycle(Some(egui::pos2(120.0, 100.0)));
        assert!(app.pick_cycle.is_none());
        assert_eq!(record.part(), part);
        assert_eq!(record_label("polygon_cut"), "Polygon cut");
    }
}
