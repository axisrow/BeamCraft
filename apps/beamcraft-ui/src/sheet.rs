// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! D05 sheet editor: hand placement of a document's projections in paper coordinates.

use crate::drawing::start_job;
use crate::tools::ToolError;
use beamcraft_commands::drawing::operations::ViewOrigin;
use beamcraft_commands::worker::{
    self, DrawingChange, DrawingHead as Doc, EditDrawing, Paper as Furniture,
};
use beamcraft_engine::drawing::sheet::{TITLE_BLOCK_HEIGHT_MM, TITLE_BLOCK_WIDTH_MM};
use beamcraft_host::control::Control;
use beamcraft_model::sheet::{DEFAULT_FRAME_INSET_MM, Sheet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

/// Two origins within this many millimetres count as aligned, and a dropped marker within
/// this distance of another view's axis snaps onto it.
const ALIGN_TOLERANCE_MM: f64 = 0.5;
/// Marker hit radius on screen.
const HIT_PX: f32 = 12.0;
const SIZES: [Sheet; 5] = [Sheet::A4, Sheet::A3, Sheet::A2, Sheet::A1, Sheet::A0];

/// The origins of movable projections in document order.
fn movable(doc: &Doc) -> Vec<[f64; 2]> {
    doc.placed
        .iter()
        .chain(&doc.sections)
        .chain(&doc.details)
        .map(|view| view.origin)
        .collect()
}

fn origin_edits(doc: &Doc, pending: &[[f64; 2]]) -> Vec<ViewOrigin> {
    doc.placed
        .iter()
        .chain(&doc.sections)
        .chain(&doc.details)
        .zip(pending)
        .filter(|(view, pending)| view.origin != **pending)
        .map(|(view, origin)| ViewOrigin {
            id: view.id,
            paper_origin_mm: *origin,
        })
        .collect()
}

/// Keeps a moved origin inside the frame interior and on the tenth-millimetre grid.
pub fn constrain(origin: [f64; 2], sheet_mm: [f64; 2], inset_mm: f64) -> [f64; 2] {
    let step = |value: f64, low: f64, high: f64| ((value * 10.0).round() / 10.0).clamp(low, high);
    [
        step(origin[0], inset_mm, sheet_mm[0] - inset_mm),
        step(origin[1], inset_mm, sheet_mm[1] - inset_mm),
    ]
}

/// Snaps a dropped origin onto any other view's aligned axis within the tolerance.
pub fn snap(origin: [f64; 2], others: &[[f64; 2]]) -> [f64; 2] {
    let mut snapped = origin;
    for other in others {
        if (snapped[0] - other[0]).abs() <= ALIGN_TOLERANCE_MM {
            snapped[0] = other[0];
        }
        if (snapped[1] - other[1]).abs() <= ALIGN_TOLERANCE_MM {
            snapped[1] = other[1];
        }
    }
    snapped
}

/// The operation whose result will update the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// Load a document.
    Load,
    /// Save the new projection origins.
    Apply,
    /// Lay on or remove the sheet.
    EditSheet {
        /// Whether the edit took the sheet off.
        remove: bool,
    },
}

/// The typed frame inset: empty is the command's own default, a finite number passes
/// through, anything else is a local refusal whose message the window shows.
pub fn parse_frame(field: &str) -> Result<Option<f64>, String> {
    let text = field.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<f64>() {
        Ok(value) if value.is_finite() => Ok(Some(value)),
        _ => Err("invalid sheet frame inset".to_owned()),
    }
}

/// The sheet editor window state.
pub struct SheetEditor {
    /// Whether the window is shown.
    pub open: bool,
    /// The document directory text field.
    pub document_dir: String,
    doc: Option<Doc>,
    worker: Option<PathBuf>,
    /// Pending origins in the order of the document's views, sections and details.
    pending: Vec<[f64; 2]>,
    note: Option<Result<String, String>>,
    job: Option<(Job, Receiver<Result<Doc, ToolError>>)>,
    drag: Option<(usize, [f64; 2], [f64; 2])>,
    /// Fixed paper size for the new sheet.
    sheet_size: Sheet,
    /// The sheet form's title-block fields as typed.
    sheet_project: String,
    /// The sheet form's author field as typed.
    sheet_author: String,
    /// The sheet form's frame inset as typed; empty is the command's own default.
    sheet_frame: String,
}

impl Default for SheetEditor {
    fn default() -> Self {
        Self {
            open: false,
            document_dir: String::new(),
            doc: None,
            worker: None,
            pending: Vec::new(),
            note: None,
            job: None,
            drag: None,
            sheet_size: Sheet::A4,
            sheet_project: String::new(),
            sheet_author: String::new(),
            sheet_frame: String::new(),
        }
    }
}

impl SheetEditor {
    /// Uses a supplied model worker when hosted outside the installed application.
    pub fn with_worker(worker: PathBuf) -> Self {
        Self {
            worker: Some(worker),
            ..Self::default()
        }
    }

    /// Shows the window and advances its background command, when open.
    pub fn window(&mut self, ctx: &egui::Context, actor: Option<&str>) {
        if !self.open {
            return;
        }
        self.poll();
        let mut open = self.open;
        crate::kit::tool_window("Sheet editor", &mut open, ctx)
            .resizable(true)
            .show(ctx, |ui| self.body(ui, actor));
        self.open = open;
    }

    fn body(&mut self, ui: &mut egui::Ui, actor: Option<&str>) {
        ui.horizontal(|ui| {
            ui.label("Document");
            if ui
                .add_enabled(
                    self.job.is_none(),
                    egui::TextEdit::singleline(&mut self.document_dir)
                        .desired_width(280.0)
                        .hint_text("path to the document directory"),
                )
                .changed()
            {
                self.doc = None;
                self.pending.clear();
                self.drag = None;
            }
            if ui
                .add_enabled(
                    self.job.is_none() && !self.document_dir.is_empty(),
                    egui::Button::new("Load"),
                )
                .clicked()
            {
                self.note = None;
                self.load();
            }
        });
        let Some(doc) = self.doc.clone() else {
            ui.label("Load a drawing document to see its sheet and move the placed views by hand.");
            self.note_view(ui);
            return;
        };
        let Some(furniture) = &doc.furniture else {
            ui.label("This document carries no sheet. Lay one on to see it here.");
            self.sheet_form(ui, actor, &doc);
            self.note_view(ui);
            return;
        };
        ui.separator();
        ui.label(format!(
            "{} — sheet {}, frame {} mm",
            doc.name,
            furniture.size.as_str(),
            furniture.frame_inset_mm
        ));
        self.preview(ui, &doc, furniture);
        let origins = movable(&doc);
        let moved = self
            .pending
            .iter()
            .zip(&origins)
            .any(|(pending, origin)| pending != origin);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    moved && self.job.is_none() && !origins.is_empty(),
                    egui::Button::new("Apply placements"),
                )
                .clicked()
            {
                self.note = None;
                self.apply(actor, &doc);
            }
            if ui.add_enabled(moved, egui::Button::new("Reset")).clicked() {
                self.pending = origins.clone();
            }
        });
        ui.label(format!(
            "{} placed views, {} sections and {} details; the primary view is placed by the document, not here.",
            doc.placed.len(),
            doc.sections.len(),
            doc.details.len()
        ));
        crate::kit::section(ui, "sheet", "Sheet", false, |ui| {
            self.sheet_form(ui, actor, &doc)
        });
        self.note_view(ui);
    }

    fn sheet_form(&mut self, ui: &mut egui::Ui, actor: Option<&str>, doc: &Doc) {
        ui.horizontal(|ui| {
            ui.label("Size");
            egui::ComboBox::from_id_salt("sheet-size")
                .selected_text(self.sheet_size.as_str())
                .show_ui(ui, |ui| {
                    for size in SIZES {
                        ui.selectable_value(&mut self.sheet_size, size, size.as_str());
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label("Project");
            ui.add(
                egui::TextEdit::singleline(&mut self.sheet_project)
                    .desired_width(200.0)
                    .hint_text("title-block project"),
            );
            ui.label("Author");
            ui.add(
                egui::TextEdit::singleline(&mut self.sheet_author)
                    .desired_width(160.0)
                    .hint_text("title-block author"),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Frame inset mm");
            ui.add(
                egui::TextEdit::singleline(&mut self.sheet_frame)
                    .desired_width(60.0)
                    .hint_text("10"),
            );
            let ready =
                !self.sheet_project.trim().is_empty() && !self.sheet_author.trim().is_empty();
            if ui
                .add_enabled(
                    ready && self.job.is_none(),
                    egui::Button::new("Apply sheet"),
                )
                .clicked()
            {
                self.note = None;
                self.apply_sheet(actor, doc, false);
            }
            if ui
                .add_enabled(self.job.is_none(), egui::Button::new("Remove sheet"))
                .clicked()
            {
                self.note = None;
                self.apply_sheet(actor, doc, true);
            }
        });
    }

    fn apply_sheet(&mut self, actor: Option<&str>, doc: &Doc, remove: bool) {
        let sheet = if remove {
            None
        } else {
            let frame_inset_mm = match parse_frame(&self.sheet_frame) {
                Ok(frame) => frame.unwrap_or(DEFAULT_FRAME_INSET_MM),
                Err(message) => {
                    self.note = Some(Err(message));
                    return;
                }
            };
            Some(Furniture {
                size: self.sheet_size,
                frame_inset_mm,
                project: self.sheet_project.clone(),
                author: self.sheet_author.clone(),
            })
        };
        self.edit(
            actor,
            doc,
            Job::EditSheet { remove },
            DrawingChange::Sheet(sheet),
        );
    }

    fn note_view(&mut self, ui: &mut egui::Ui) {
        match &self.note {
            Some(Ok(message)) => {
                ui.label(message);
            }
            Some(Err(message)) => {
                ui.colored_label(egui::Color32::from_rgb(230, 80, 60), message);
            }
            None => {}
        }
    }

    /// The sheet preview: paper, frame, title block and one marker per view.
    fn preview(&mut self, ui: &mut egui::Ui, doc: &Doc, furniture: &Furniture) {
        let [width_mm, height_mm] = furniture.size.size_mm();
        let available = ui.available_size();
        let scale = (available.x / width_mm as f32)
            .min(available.y / height_mm as f32)
            .clamp(0.5, 2.5);
        let size = egui::vec2(width_mm as f32 * scale, height_mm as f32 * scale);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let painter = ui.painter();
        let to_screen = |p: [f64; 2]| {
            egui::pos2(
                rect.left() + (p[0] as f32) * scale,
                rect.bottom() - (p[1] as f32) * scale,
            )
        };
        let to_paper = |pos: egui::Pos2| -> [f64; 2] {
            [
                ((pos.x - rect.left()) / scale) as f64,
                ((rect.bottom() - pos.y) / scale) as f64,
            ]
        };
        let frame = egui::Rect::from_min_max(
            to_screen([
                furniture.frame_inset_mm,
                height_mm - furniture.frame_inset_mm,
            ]),
            to_screen([
                width_mm - furniture.frame_inset_mm,
                furniture.frame_inset_mm,
            ]),
        );
        painter.rect_filled(rect, 0, egui::Color32::from_gray(250));
        painter.rect_stroke(
            frame,
            0,
            egui::Stroke::new(1.0, egui::Color32::BLACK),
            egui::StrokeKind::Inside,
        );
        // Title block: a plain box with the two authored fields, bottom right; the engine's
        // own block size, so the preview shows the same block the export draws and enforces.
        let block = egui::Rect::from_min_max(
            egui::pos2(
                frame.right() - TITLE_BLOCK_WIDTH_MM as f32 * scale,
                frame.bottom() - TITLE_BLOCK_HEIGHT_MM as f32 * scale,
            ),
            egui::pos2(frame.right(), frame.bottom()),
        );
        painter.rect_stroke(
            block,
            0,
            egui::Stroke::new(0.75, egui::Color32::BLACK),
            egui::StrokeKind::Inside,
        );
        painter.text(
            block.left_top() + egui::vec2(4.0, 10.0),
            egui::Align2::LEFT_TOP,
            format!("PROJECT  {}", furniture.project),
            egui::FontId::proportional(10.0),
            egui::Color32::BLACK,
        );
        painter.text(
            block.left_top() + egui::vec2(4.0, 24.0),
            egui::Align2::LEFT_TOP,
            format!("AUTHOR  {}", furniture.author),
            egui::FontId::proportional(10.0),
            egui::Color32::BLACK,
        );
        // Align guides while a marker is dragged.
        let origins = movable(doc);
        if let Some((index, ..)) = &self.drag
            && let Some(origin) = self.pending.get(*index)
        {
            for other in origins
                .iter()
                .enumerate()
                .filter(|(other, _)| other != index)
                .map(|(_, origin)| *origin)
                .chain(std::iter::once(doc.primary.origin))
            {
                if (origin[0] - other[0]).abs() <= ALIGN_TOLERANCE_MM {
                    painter.line_segment(
                        [to_screen([other[0], 0.0]), to_screen([other[0], height_mm])],
                        egui::Stroke::new(0.5, egui::Color32::from_rgb(60, 120, 230)),
                    );
                }
                if (origin[1] - other[1]).abs() <= ALIGN_TOLERANCE_MM {
                    painter.line_segment(
                        [to_screen([0.0, other[1]]), to_screen([width_mm, other[1]])],
                        egui::Stroke::new(0.5, egui::Color32::from_rgb(60, 120, 230)),
                    );
                }
            }
        }
        let marker = |painter: &egui::Painter, origin: [f64; 2], label: String, color| {
            let pos = to_screen(origin);
            painter.circle_filled(pos, 4.0, color);
            painter.text(
                pos + egui::vec2(6.0, -6.0),
                egui::Align2::LEFT_BOTTOM,
                label,
                egui::FontId::proportional(10.0),
                color,
            );
        };
        marker(
            painter,
            doc.primary.origin,
            format!(
                "primary {} 1:{}",
                doc.primary.plane.as_deref().unwrap_or_default(),
                fmt_number(doc.primary.scale_denominator)
            ),
            egui::Color32::from_gray(120),
        );
        // One marker per movable view, flat in document order: views, sections, details.
        let mut labels = Vec::new();
        for view in &doc.placed {
            labels.push(format!(
                "{} 1:{}",
                view.plane.as_deref().unwrap_or_default(),
                fmt_number(view.scale_denominator)
            ));
        }
        for section in &doc.sections {
            labels.push(format!(
                "{} 1:{}",
                section.plane.as_deref().unwrap_or_default(),
                fmt_number(section.scale_denominator)
            ));
        }
        for detail in &doc.details {
            labels.push(format!("1:{}", fmt_number(detail.scale_denominator)));
        }
        for ((index, origin), label) in origins.iter().enumerate().zip(&labels) {
            let origin = self.pending.get(index).copied().unwrap_or(*origin);
            marker(
                painter,
                origin,
                label.clone(),
                egui::Color32::from_rgb(20, 90, 200),
            );
        }
        // Drag a placed marker: grab the nearest one under the pointer.
        if let Some(pointer) = response.interact_pointer_pos() {
            let paper = to_paper(pointer);
            if response.drag_started() {
                let hit = origins.iter().enumerate().find(|(index, origin)| {
                    let origin = self.pending.get(*index).copied().unwrap_or(**origin);
                    let screen = to_screen(origin);
                    ((screen - pointer).length() as f64) <= HIT_PX as f64
                });
                if let Some((index, origin)) = hit {
                    self.drag = Some((index, paper, *origin));
                }
            } else if let Some((index, grab, start)) = &self.drag {
                let moved = [start[0] + paper[0] - grab[0], start[1] + paper[1] - grab[1]];
                let constrained =
                    constrain(moved, furniture.size.size_mm(), furniture.frame_inset_mm);
                if let Some(slot) = self.pending.get_mut(*index) {
                    *slot = constrained;
                }
            }
        }
        if response.drag_stopped()
            && let Some((index, ..)) = self.drag.take()
        {
            let others = origins
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(_, origin)| *origin)
                .chain(std::iter::once(doc.primary.origin))
                .collect::<Vec<_>>();
            if let Some(origin) = self.pending.get(index) {
                let snapped = snap(*origin, &others);
                if let Some(slot) = self.pending.get_mut(index) {
                    *slot = snapped;
                }
            }
        }
    }

    fn apply(&mut self, actor: Option<&str>, doc: &Doc) {
        self.edit(
            actor,
            doc,
            Job::Apply,
            DrawingChange::MoveViews(origin_edits(doc, &self.pending)),
        );
    }

    fn load(&mut self) {
        let directory = PathBuf::from(&self.document_dir);
        self.start(Job::Load, move |worker, control| {
            worker::drawing_at(worker, directory, None, control)
        });
    }

    fn edit(&mut self, actor: Option<&str>, doc: &Doc, job: Job, change: DrawingChange) {
        let request = EditDrawing {
            directory: PathBuf::from(&self.document_dir),
            expected: doc.revision_id,
            actor: actor.map(str::to_owned),
            change,
        };
        self.start(job, move |worker, control| {
            worker::edit_drawing_at(worker, request, control)
        });
    }

    fn start(
        &mut self,
        job: Job,
        work: impl FnOnce(&Path, &Control) -> Result<Doc, worker::Failure> + Send + 'static,
    ) {
        match start_job(self.worker.clone(), work) {
            Ok(rx) => self.job = Some((job, rx)),
            Err(error) => self.note = Some(Err(error.to_string())),
        }
    }

    fn poll(&mut self) {
        let Some((job, rx)) = &self.job else { return };
        let job = *job;
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                if job == Job::Load {
                    "BACKEND_UNAVAILABLE"
                } else {
                    "OUTCOME_UNKNOWN"
                },
                "The sheet operation ended without a result.",
            )),
        };
        self.job = None;
        match result {
            Ok(doc) => {
                self.pending = movable(&doc);
                if let Some(furniture) = &doc.furniture {
                    self.sheet_size = furniture.size;
                    self.sheet_project.clone_from(&furniture.project);
                    self.sheet_author.clone_from(&furniture.author);
                    self.sheet_frame = fmt_number(furniture.frame_inset_mm);
                }
                self.doc = Some(doc);
                let message = match job {
                    Job::Load => None,
                    Job::Apply => Some("Placements applied."),
                    Job::EditSheet { remove: true } => Some("Sheet removed."),
                    Job::EditSheet { remove: false } => Some("Sheet applied."),
                };
                if let Some(message) = message {
                    self.note = Some(Ok(message.to_owned()));
                }
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.doc = None;
                    self.load();
                }
                self.note = Some(Err(error.to_string()));
            }
        }
    }
}

fn fmt_number(value: f64) -> String {
    format!("{value}")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn moved_origins_stay_in_the_frame_and_on_the_grid() {
        let sheet = [297.0, 420.0];
        assert_eq!(constrain([150.0, 200.0], sheet, 10.0), [150.0, 200.0]);
        // Drag noise rounds to the tenth-millimetre grid.
        assert_eq!(
            constrain([150.3000004, 200.4999999], sheet, 10.0),
            [150.3, 200.5]
        );
        // The frame clamps: a marker never leaves the interior.
        assert_eq!(constrain([-40.0, 1000.0], sheet, 10.0), [10.0, 410.0]);
    }

    #[test]
    fn a_drop_within_tolerance_snaps_onto_the_aligned_axis() {
        let others = [[200.0, 60.0]];
        assert_eq!(snap([200.4, 61.0], &others), [200.0, 61.0]);
        // Each axis snaps on its own: 0.6 mm off is beyond the tolerance and stays.
        assert_eq!(snap([200.4, 60.6], &others), [200.0, 60.6]);
        assert_eq!(snap([201.2, 60.0], &others), [201.2, 60.0]);
        // Both axes align in one gesture.
        assert_eq!(
            snap([240.4, 60.4], &[[240.0, 60.0], [200.0, 60.0]]),
            [240.0, 60.0]
        );
    }

    #[test]
    fn the_frame_field_reads_empty_as_the_default_and_refuses_junk() {
        assert_eq!(parse_frame(""), Ok(None));
        assert_eq!(parse_frame("   "), Ok(None));
        assert_eq!(parse_frame("10"), Ok(Some(10.0)));
        assert_eq!(parse_frame(" 12.5 "), Ok(Some(12.5)));
        assert!(parse_frame("wide").is_err());
        assert!(parse_frame("nan").is_err());
        assert!(parse_frame("inf").is_err());
    }

    #[test]
    fn the_form_starts_on_a4() {
        assert_eq!(SheetEditor::default().sheet_size, Sheet::A4);
    }
}
