// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! D03 drawing document window: read a verified head, publish and export immutable versions.

use crate::command;
use crate::tools::ToolError;
use beamcraft_commands::drawing::operations::Format;
use beamcraft_commands::worker::{
    self, DrawingChange, DrawingExport, DrawingHead, DrawingVersion, EditDrawing,
};
use beamcraft_host::control::{Cancellation, Control};
use beamcraft_model::drawing::Freshness;
use beamcraft_model::id::{DocumentVersionId, RevisionId};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

enum Finished {
    Loaded(Box<DrawingHead>, bool),
    Versions(Vec<DrawingVersion>),
    Edited(Box<DrawingHead>),
    Exported(Format, usize),
}

/// The drawing document window state: one document directory at a time.
#[derive(Default)]
pub struct Manager {
    /// Whether the window is shown.
    pub open: bool,
    doc: Option<DrawingHead>,
    /// The published versions of the loaded document, in journal order.
    versions: Option<Vec<DrawingVersion>>,
    /// The document directory text field.
    document_dir: String,
    /// The version identity the next export names, kept on the newest published version.
    version_field: String,
    /// The export destination text field.
    export_path: String,
    /// Whether the export writes PDF instead of SVG.
    export_pdf: bool,
    note: Option<Result<String, String>>,
    job: Option<Receiver<Result<Finished, ToolError>>>,
    editing: bool,
    model_pin: Option<beamcraft_engine::ViewPin>,
    reload_pending: bool,
}

impl Manager {
    /// Coalesce changes while a worker job is running or the window is closed.
    pub(crate) fn observe_model(&mut self, pin: Option<beamcraft_engine::ViewPin>) {
        if self.model_pin != pin {
            self.model_pin = pin;
            self.reload_pending = self.doc.is_some() || self.job.is_some();
        }
    }

    /// Shows the window and advances its background command, when open.
    pub fn window(&mut self, ctx: &egui::Context, model_store: Option<&Path>, actor: Option<&str>) {
        if !self.open {
            return;
        }
        self.poll(model_store);
        if self.reload_pending && self.job.is_none() {
            self.reload_pending = false;
            if self.doc.is_some() {
                self.doc = None;
                self.load(model_store, true);
            }
        }
        let mut open = self.open;
        crate::kit::tool_window("Drawing document", &mut open, ctx)
            .resizable(true)
            .show(ctx, |ui| self.body(ui, model_store, actor));
        self.open = open;
    }

    fn body(&mut self, ui: &mut egui::Ui, model_store: Option<&Path>, actor: Option<&str>) {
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
                self.versions = None;
                self.version_field.clear();
            }
            if ui
                .add_enabled(
                    self.job.is_none() && !self.document_dir.is_empty(),
                    egui::Button::new("Load"),
                )
                .clicked()
            {
                self.note = None;
                self.load(model_store, false);
            }
        });
        let Some(doc) = &self.doc else {
            ui.label("Load a drawing document directory to publish or export a version.");
            self.note_view(ui);
            return;
        };
        ui.separator();
        ui.label(format!(
            "{} — {}, freshness {}",
            doc.name,
            doc.state.as_str(),
            doc.freshness.as_str()
        ));
        match doc.latest_published {
            Some(version) => ui.label(format!("Newest published version {version}.")),
            None => ui.label("Never published."),
        };
        if self.reload_pending {
            ui.label("Model changed; waiting for the live preview.");
        } else if let Some(preview) = &doc.preview {
            wireframe(ui, preview);
            if doc.freshness == Freshness::Stale
                && let Some(store) = model_store
                && ui
                    .add_enabled(
                        self.job.is_none(),
                        egui::Button::new("Refresh draft from preview"),
                    )
                    .clicked()
            {
                let change = DrawingChange::Refresh {
                    store: store.to_owned(),
                    manifest: preview.manifest.clone(),
                };
                self.edit(actor, doc.revision_id, change);
                return;
            }
        } else if model_store.is_some() {
            ui.label("Live preview unavailable.");
        }
        if ui
            .add_enabled(
                self.job.is_none() && doc.freshness != Freshness::Stale,
                egui::Button::new("Publish as a new version"),
            )
            .clicked()
        {
            self.note = None;
            self.edit(actor, doc.revision_id, DrawingChange::Publish);
        }
        ui.separator();
        ui.label("Published versions:");
        egui::ScrollArea::vertical()
            .max_height(90.0)
            .show(ui, |ui| match &self.versions {
                None => {
                    ui.label("Not read yet.");
                }
                Some(versions) if versions.is_empty() => {
                    ui.label("No published versions yet.");
                }
                Some(versions) => {
                    for entry in versions {
                        ui.label(format!(
                            "{} — source {}",
                            entry.id, entry.source_revision_id
                        ));
                    }
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Version");
            ui.add(
                egui::TextEdit::singleline(&mut self.version_field)
                    .desired_width(280.0)
                    .hint_text("a published version identity"),
            );
        });
        ui.horizontal(|ui| {
            ui.label("File");
            ui.add(
                egui::TextEdit::singleline(&mut self.export_path)
                    .desired_width(240.0)
                    .hint_text("new destination file"),
            );
            ui.checkbox(&mut self.export_pdf, "PDF");
            if ui
                .add_enabled(
                    self.job.is_none()
                        && !self.version_field.is_empty()
                        && !self.export_path.is_empty(),
                    egui::Button::new("Export"),
                )
                .clicked()
            {
                self.note = None;
                self.export();
            }
        });
        self.note_view(ui);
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

    fn load(&mut self, model_store: Option<&Path>, keep_selection: bool) {
        let directory = PathBuf::from(&self.document_dir);
        let model_store = model_store.map(Path::to_path_buf);
        self.start(move |worker, control| {
            worker::drawing_at(worker, directory, model_store, control)
                .map(|doc| Finished::Loaded(Box::new(doc), keep_selection))
        });
    }

    fn edit(&mut self, actor: Option<&str>, expected: RevisionId, change: DrawingChange) {
        let request = EditDrawing {
            directory: PathBuf::from(&self.document_dir),
            expected,
            actor: actor.map(str::to_owned),
            change,
        };
        self.start(move |worker, control| {
            worker::edit_drawing_at(worker, request, control)
                .map(|doc| Finished::Edited(Box::new(doc)))
        });
        self.editing = self.job.is_some();
    }

    fn export(&mut self) {
        let Ok(version) = DocumentVersionId::parse(self.version_field.trim()) else {
            self.note = Some(Err("Enter the identity of a published version.".to_owned()));
            return;
        };
        let format = if self.export_pdf {
            Format::Pdf
        } else {
            Format::Svg
        };
        let request = DrawingExport {
            directory: PathBuf::from(&self.document_dir),
            version,
            format,
            destination: PathBuf::from(&self.export_path),
        };
        self.start(move |worker, control| {
            worker::export_drawing_at(worker, request, control)
                .map(|bytes| Finished::Exported(format, bytes))
        });
    }

    fn start(
        &mut self,
        work: impl FnOnce(&Path, &Control) -> Result<Finished, worker::Failure> + Send + 'static,
    ) {
        match start_job(None, work) {
            Ok(job) => self.job = Some(job),
            Err(error) => self.note = Some(Err(error.to_string())),
        }
    }

    fn poll(&mut self, model_store: Option<&Path>) {
        let Some(rx) = &self.job else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                if self.editing {
                    "OUTCOME_UNKNOWN"
                } else {
                    "BACKEND_UNAVAILABLE"
                },
                "The drawing operation ended without a result.",
            )),
        };
        self.job = None;
        let edited = std::mem::take(&mut self.editing);
        match result {
            Ok(Finished::Loaded(doc, keep_selection)) => {
                if !keep_selection {
                    self.version_field = doc
                        .latest_published
                        .map_or_else(String::new, |v| v.to_string());
                }
                self.doc = Some(*doc);
                let directory = PathBuf::from(&self.document_dir);
                self.start(move |worker, control| {
                    worker::drawing_versions_at(worker, directory, control).map(Finished::Versions)
                });
            }
            Ok(Finished::Versions(versions)) => self.versions = Some(versions),
            Ok(Finished::Edited(doc)) => {
                self.note = Some(Ok(doc.version.map_or_else(
                    || "Refreshed draft. Publish to export this revision.".to_owned(),
                    |version| format!("Published version {version}."),
                )));
                let draft = doc.version.is_none();
                self.doc = Some(*doc);
                self.load(model_store, draft);
            }
            Ok(Finished::Exported(format, bytes)) => {
                self.note = Some(Ok(format!("Exported {}, {bytes} bytes.", format.as_str())));
            }
            Err(error) => {
                if edited && error.code == "OUTCOME_UNKNOWN" {
                    self.doc = None;
                    self.load(model_store, false);
                }
                self.note = Some(Err(error.to_string()));
            }
        }
    }
}

/// Fit the projected geometry as a group, preserving the relative paper origins.
fn wireframe(ui: &mut egui::Ui, preview: &worker::LivePreview) {
    ui.label("Live model • primary and placed views only • not a published version");
    let mut bounds = egui::Rect::NOTHING;
    let point = |[x, y]: [f64; 2]| egui::pos2(x as f32, -y as f32);
    for edge in &preview.edges {
        for endpoint in edge {
            bounds.extend_with(point(*endpoint));
        }
    }
    if preview.edges.is_empty() {
        return;
    }
    let size = egui::vec2(ui.available_width().clamp(200.0, 800.0), 240.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let scale = ((size.x - 16.0) / bounds.width().max(1.0))
        .min((size.y - 16.0) / bounds.height().max(1.0));
    let screen = |p| rect.center() + (point(p) - bounds.center()) * scale;
    let stroke = egui::Stroke::new(1.0, ui.visuals().text_color());
    for edge in &preview.edges {
        painter.line_segment(edge.map(screen), stroke);
    }
}

/// Runs a drawing or sheet operation on the supervised model worker.
pub(crate) fn start_job<T: Send + 'static>(
    executable: Option<PathBuf>,
    work: impl FnOnce(&Path, &Control) -> Result<T, worker::Failure> + Send + 'static,
) -> Result<Receiver<Result<T, ToolError>>, ToolError> {
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("beamcraft-drawing".into())
        .spawn(move || {
            let result = (|| {
                let worker = executable.map_or_else(command::model_worker, Ok)?;
                let control = command::control_for(Cancellation::default())?;
                Ok(work(&worker, &control)?)
            })();
            let _ = tx.send(result);
        })
        .map_err(|_| {
            ToolError::local(
                "BACKEND_UNAVAILABLE",
                "The drawing operation could not be started.",
            )
        })?;
    Ok(rx)
}
