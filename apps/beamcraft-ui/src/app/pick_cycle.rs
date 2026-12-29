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
//! - A selected record shows in the properties panel, where a plane record can be changed
//!   and any record removed, through the same commands as the CLI.
//! - A selected plane record also shows an arrow grip along its normal: dragging it moves the
//!   cut plane, released as one `update-cut`.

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

/// A drag of the selected plane cut's arrow grip: where it began, the screen movement of one
/// millimetre along the cut normal, and the distance the drag names now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CutDrag {
    from: egui::Pos2,
    per_mm: egui::Vec2,
    distance_mm: f64,
}

/// Where the selected plane record's arrow grip sits: the mark, the screen direction of one
/// millimetre along the world normal, and the record.
struct CutGrip {
    at: egui::Pos2,
    per_mm: egui::Vec2,
    record: Fabrication,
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

/// The record panel's edit fields for a selected plane record (part-local values).
pub(crate) struct RecordForm {
    /// The record the fields were loaded from: (part, kind, ordinal).
    of: Option<(ElementId, RecordKind, u16)>,
    point: [String; 3],
    normal: [String; 3],
    keep_positive: bool,
    /// The fields of a chamfer along an edge.
    edge: super::fit_panel::EdgeForm,
}

impl Default for RecordForm {
    fn default() -> Self {
        Self {
            of: None,
            point: Default::default(),
            normal: Default::default(),
            keep_positive: true,
            edge: Default::default(),
        }
    }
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

fn number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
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

    /// The arrow grip of the selected plane record, `None` when no plane record is selected,
    /// its mark is off screen or its normal points along the view.
    fn cut_grip(&self, rect: egui::Rect, view: &crate::camera::View) -> Option<CutGrip> {
        if !self.show_cuts {
            return None;
        }
        let (part, kind, ordinal) = self.picked_record?;
        let record = self.picked_fabrication()?;
        let (_, normal, _) = record.plane?;
        let at = self
            .record_marks
            .marks
            .iter()
            .find(|(p, k, o, _)| *p == part && *k == kind && *o == ordinal)
            .map(|m| m.3)?;
        let rotation = self
            .props
            .details()
            .and_then(|d| d.orientation_xyzw)
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let world = beamcraft_engine::solid::rotate_vector(normal, rotation);
        let length = (world[0] * world[0] + world[1] * world[1] + world[2] * world[2]).sqrt();
        if !(length.is_finite() && length > 0.0) {
            return None;
        }
        let origin = self.view_origin();
        let start = crate::grid::project(at, rect, view, origin)?;
        let probe = 100.0;
        let ahead = std::array::from_fn(|i| {
            at.get(i).copied().unwrap_or(0.0)
                + world.get(i).copied().unwrap_or(0.0) / length * probe
        });
        let end = crate::grid::project(ahead, rect, view, origin)?;
        let per_mm = (end - start) / probe as f32;
        (per_mm.length() > 1e-4).then_some(CutGrip {
            at: start,
            per_mm,
            record,
        })
    }

    /// Draws the selected plane record's arrow grip, and the moved plane during a drag.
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
        let direction = grip.per_mm.normalized();
        let colour = palette.link;
        let stroke = egui::Stroke::new(2.0, colour);
        let offset = self
            .cut_drag
            .map_or(egui::Vec2::ZERO, |d| grip.per_mm * d.distance_mm as f32);
        let base = grip.at + offset;
        let tip = base + direction * ARROW;
        painter.line_segment([base, tip], stroke);
        let side = egui::vec2(-direction.y, direction.x) * 5.0;
        painter.add(egui::Shape::convex_polygon(
            vec![tip + direction * 8.0, tip + side, tip - side],
            colour,
            egui::Stroke::NONE,
        ));
        if let Some(drag) = self.cut_drag {
            painter.add(egui::Shape::dashed_line(&[grip.at, base], stroke, 4.0, 3.0));
            painter.text(
                tip + egui::vec2(10.0, -10.0),
                egui::Align2::LEFT_BOTTOM,
                format!("{:+.1} mm", drag.distance_mm),
                egui::FontId::proportional(11.5),
                colour,
            );
        }
    }

    /// Takes the pointer for the selected plane record's arrow grip: a drag from the arrow
    /// moves the cut along its normal and the release saves it. `true` while the grip holds
    /// the pointer.
    pub(super) fn cut_grip_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &crate::camera::View,
    ) -> bool {
        let Some(grip) = self.cut_grip(response.rect, view) else {
            self.cut_drag = None;
            return false;
        };
        let pointer = ui.input(|i| i.pointer.interact_pos());
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(pos) = ui.input(|i| i.pointer.press_origin())
        {
            let direction = grip.per_mm.normalized();
            let (base, tip) = (grip.at, grip.at + direction * (ARROW + 8.0));
            let along = (pos - base).dot(direction);
            let across = (pos - base)
                .dot(egui::vec2(-direction.y, direction.x))
                .abs();
            if (0.0..=ARROW + 12.0).contains(&along) && across <= 7.0 || pos.distance(tip) <= 9.0 {
                self.cut_drag = Some(CutDrag {
                    from: pos,
                    per_mm: grip.per_mm,
                    distance_mm: 0.0,
                });
            }
        }
        let Some(mut drag) = self.cut_drag else {
            return false;
        };
        if let Some(pos) = pointer {
            let moved = pos - drag.from;
            let distance = f64::from(moved.dot(drag.per_mm) / drag.per_mm.length_sq());
            // Whole millimetres, or tenths with Shift.
            let step = if ui.input(|i| i.modifiers.shift) {
                0.1
            } else {
                1.0
            };
            drag.distance_mm = (distance / step).round() * step;
            self.cut_drag = Some(drag);
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            self.cut_drag = None;
            if drag.distance_mm.abs() >= 0.05 {
                self.move_picked_cut(&grip.record, drag.distance_mm);
            }
        }
        true
    }

    /// Moves a plane record along its own normal by `distance_mm`, as one `update-cut`.
    fn move_picked_cut(&mut self, record: &Fabrication, distance_mm: f64) {
        let Some((point, normal, keep_positive)) = record.plane else {
            return;
        };
        let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if !(length.is_finite() && length > 0.0) {
            return;
        }
        if let Some((part, kind, ordinal)) = self.picked_record {
            self.record_form.of = Some((part, kind, ordinal));
        }
        let edit = OpId::parse(&record.operation_id)
            .map_err(|error| error.to_string())
            .map(|operation_id| FabricationEdit::UpdateCut {
                operation_id,
                plane: CuttingPlane {
                    point_mm: std::array::from_fn(|i| {
                        point.get(i).copied().unwrap_or(0.0)
                            + normal.get(i).copied().unwrap_or(0.0) / length * distance_mm
                    }),
                    normal,
                    keep: if keep_positive {
                        KeepSide::Positive
                    } else {
                        KeepSide::Negative
                    },
                },
            });
        self.run_record_edit(edit, "Cut moved.");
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
            if let Some((point, normal, keep_positive)) = record.plane {
                self.record_form.point = point.map(|v| format!("{v:.1}"));
                self.record_form.normal = normal.map(|v| format!("{v:.4}"));
                self.record_form.keep_positive = keep_positive;
            }
            if let Some(chamfer) = &record.chamfer {
                self.record_form.edge = chamfer.into();
            }
        }
        let busy = self.fit.busy() || self.other_command_running();
        let title = record_label(&record.kind);
        let mut weld = None;
        kit::section(ui, "record", title, true, |ui| {
            kit::prop_info(ui, "Record", Some(&record.operation_id), "");
            if record.plane.is_some() {
                ui.label(
                    egui::RichText::new("Plane in the part's own coordinates")
                        .size(11.0)
                        .color(crate::theme::Palette::current(ui).muted),
                );
                for (label, value) in ["Point X, mm", "Point Y, mm", "Point Z, mm"]
                    .into_iter()
                    .zip(&mut self.record_form.point)
                {
                    super::field(ui, label, value);
                }
                for (label, value) in ["Normal X", "Normal Y", "Normal Z"]
                    .into_iter()
                    .zip(&mut self.record_form.normal)
                {
                    super::field(ui, label, value);
                }
                kit::prop_row(ui, "Keep side", |ui| {
                    ui.radio_value(&mut self.record_form.keep_positive, true, "Positive");
                    ui.radio_value(&mut self.record_form.keep_positive, false, "Negative");
                });
            }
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
                if (record.plane.is_some() || record.chamfer.is_some())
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
        let form = &self.record_form;
        if let Some(chamfer) = &record.chamfer {
            let edit = form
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
            return;
        }
        let read = |values: &[String; 3], label: &str| -> Result<[f64; 3], String> {
            let mut out = [0.0; 3];
            for (slot, text) in out.iter_mut().zip(values) {
                *slot = number(text).ok_or_else(|| format!("{label}: enter a number."))?;
            }
            Ok(out)
        };
        let edit = (|| {
            Ok(FabricationEdit::UpdateCut {
                operation_id: OpId::parse(&record.operation_id)
                    .map_err(|error| error.to_string())?,
                plane: CuttingPlane {
                    point_mm: read(&form.point, "Point")?,
                    normal: read(&form.normal, "Normal")?,
                    keep: if form.keep_positive {
                        KeepSide::Positive
                    } else {
                        KeepSide::Negative
                    },
                },
            })
        })();
        self.run_record_edit(edit, "Cut changed.");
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
