// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The native IFC export form. The worker writes the file and reports the result.

use super::{App, field};
use crate::command;
use crate::tools::ToolError;
use beamcraft_commands::worker::{ExportedIfc, IfcExport, export_ifc_at};
use beamcraft_host::control::Cancellation;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// The longest an output path may be, in bytes; the command itself refuses longer arguments.
const MAX_PATH: usize = 4096;

/// The export form's state between frames; everything else is on [`App`].
pub(crate) struct Form {
    /// Whether the page shows the form.
    open: bool,
    /// Where the IFC file is written, as typed (`--out`).
    pub(super) path: String,
    /// Whether an existing file may be replaced (`--overwrite`).
    overwrite: bool,
    /// The running `export-ifc`, if any.
    pub(super) job: Option<Receiver<Result<String, String>>>,
    /// The last outcome, shown under the form.
    pub(super) note: Option<Result<String, String>>,
}

impl Form {
    pub(super) fn new() -> Self {
        Self {
            open: false,
            path: String::new(),
            overwrite: false,
            job: None,
            note: None,
        }
    }

    /// Shows the form, seeding the output path from the model's own folder when the user has
    /// not typed one.
    pub(crate) fn open(&mut self, store: &Path) {
        self.open = true;
        self.note = None;
        if self.path.trim().is_empty()
            && let Some(suggested) = suggested(store)
        {
            self.path = suggested;
        }
    }

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Reads the reply of the running export, if it has arrived.
    fn poll(&mut self) {
        let Some(rx) = &self.job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("The export outcome is unknown. Check the output file before retrying.".into())
            }
        };
        self.job = None;
        self.note = Some(result);
    }

    /// Exports the accepted revision on the model worker.
    fn start(&mut self, store: &Path) {
        let request = match prepare(store, &self.path, self.overwrite) {
            Ok(request) => request,
            Err(message) => {
                self.note = Some(Err(message));
                return;
            }
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-export-ifc".into())
            .spawn(move || {
                let result = command::model_worker()
                    .and_then(|worker| {
                        let control = command::control_for(Cancellation::default())?;
                        export_ifc_at(&worker, request, &control).map_err(ToolError::from)
                    })
                    .map(|report| summary(&report))
                    .map_err(|error| {
                        if error.code == "OUTCOME_UNKNOWN" {
                            "The export outcome is unknown. Check the output file before retrying."
                                .into()
                        } else {
                            error.to_string()
                        }
                    });
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.job = Some(rx);
                self.note = None;
            }
            Err(_) => self.note = Some(Err("The export command could not be started.".into())),
        }
    }

    /// Draws the form's fields and buttons on the Export page; `outer_busy` disables them while
    /// the window runs a command of its own. `read_only` is a window on a received IFC file:
    /// there is no store to export, so the form only offers the pair's other half, «Open
    /// IFC…» (issue 614). Returns true when «Open IFC…» was clicked.
    fn ui(&mut self, ui: &mut egui::Ui, store: &Path, outer_busy: bool, read_only: bool) -> bool {
        let mut open_clicked = false;
        self.poll();
        if self.busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        let busy = self.busy() || outer_busy;
        let palette = crate::theme::Palette::current(ui);
        ui.add_space(12.0);
        ui.label(crate::theme::bold("IFC", 14.0));
        ui.label(
            egui::RichText::new(if read_only {
                "This window shows a received IFC file. Open another one read-only, or open a \
                 model store to export it."
            } else {
                "Writes the model's accepted revision as an IFC4 STEP file."
            })
            .small()
            .color(palette.muted),
        );
        if !read_only {
            field(ui, "Output file", &mut self.path);
            ui.add(egui::Checkbox::new(
                &mut self.overwrite,
                "Replace an existing file",
            ));
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if crate::theme::button(ui, crate::theme::Kind::Secondary, "Open IFC…", !busy).clicked()
            {
                open_clicked = true;
            }
            if !read_only
                && crate::theme::button(ui, crate::theme::Kind::Primary, "Export IFC", !busy)
                    .clicked()
            {
                self.start(store);
            }
            if crate::theme::button(ui, crate::theme::Kind::Secondary, "Close", true).clicked() {
                self.open = false;
                self.note = None;
            }
            if busy {
                ui.spinner();
                ui.label("Exporting…");
            }
        });
        match &self.note {
            Some(Ok(note)) => {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(note.as_str()).color(palette.muted));
            }
            Some(Err(error)) => {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(error).color(palette.error).strong());
            }
            None => {}
        }
        open_clicked
    }
}

/// The output path the form suggests: the model's own folder and name, with an `.ifc` ending.
fn suggested(store: &Path) -> Option<String> {
    let name = store.file_name()?.to_str()?;
    let parent = store.parent()?;
    Some(
        parent
            .join(format!("{name}.ifc"))
            .to_string_lossy()
            .into_owned(),
    )
}

fn prepare(store: &Path, output: &str, overwrite: bool) -> Result<IfcExport, String> {
    let output = output.trim();
    if output.is_empty() {
        return Err("Output file: enter where the IFC file is written".into());
    }
    if output.len() > MAX_PATH {
        return Err(format!("Output file: at most {MAX_PATH} bytes"));
    }
    Ok(IfcExport {
        store: store.to_path_buf(),
        output: output.into(),
        overwrite,
    })
}

fn summary(report: &ExportedIfc) -> String {
    let noun = if report.total_findings == 1 {
        "finding"
    } else {
        "findings"
    };
    let sha = report.sha256.chars().take(12).collect::<String>();
    format!(
        "Exported {} of {} elements with {} {noun} ({}), {} bytes, sha256 {sha}….",
        report.exported,
        report.elements_total,
        report.total_findings,
        report.status.as_str(),
        report.bytes
    )
}

impl App {
    /// Opens the Export page's IFC form, as a click on its row does.
    pub(crate) fn open_menu_export(&mut self) {
        self.menu_export.open(&self.source.store);
    }

    /// Whether the Export page's IFC form is shown.
    pub(crate) fn menu_export_open(&self) -> bool {
        self.menu_export.open
    }

    /// The Export page's IFC form; the page calls this while the section is shown.
    pub(crate) fn menu_export_ui(&mut self, ui: &mut egui::Ui, outer_busy: bool) {
        let store = self.source.store.clone();
        let read_only = self.source.read_only();
        if self.menu_export.ui(ui, &store, outer_busy, read_only) {
            // «Open IFC…» (issue 614): the visible entry of the pair next to «Export IFC».
            self.browse(ui.ctx(), super::Browse::OpenIfc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_prepares_the_output_and_replacement_choice() {
        for overwrite in [true, false] {
            assert_eq!(
                prepare(Path::new("S"), " /m/model.ifc ", overwrite).unwrap(),
                IfcExport {
                    store: "S".into(),
                    output: "/m/model.ifc".into(),
                    overwrite
                }
            );
        }
    }

    #[test]
    fn an_empty_or_oversized_path_refuses_without_a_command() {
        assert!(
            prepare(Path::new("S"), "", false)
                .unwrap_err()
                .contains("Output file")
        );
        assert!(
            prepare(Path::new("S"), "   ", false)
                .unwrap_err()
                .contains("Output file")
        );
        assert!(
            prepare(Path::new("S"), &"x".repeat(MAX_PATH + 1), false)
                .unwrap_err()
                .contains("at most")
        );
    }

    #[test]
    fn the_summary_reports_the_installed_file_and_findings() {
        let report = ExportedIfc {
            status: beamcraft_commands::export::Status::OkWithLosses,
            exported: 2,
            elements_total: 3,
            total_findings: 1,
            bytes: 4321,
            sha256: "0123456789abcdef".into(),
        };
        assert_eq!(
            summary(&report),
            "Exported 2 of 3 elements with 1 finding (ok_with_losses), 4321 bytes, sha256 0123456789ab…."
        );
    }
}
