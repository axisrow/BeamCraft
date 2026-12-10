// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The Numbering bench (#846): preview part and assembly marks, inspect their approval state
//! and apply the reviewed proposal to the model.

use super::App;
use crate::command;
use crate::tools::ToolError;
use beamcraft_commands::worker::{self, NumberingApproval, NumberingPreview};
use beamcraft_engine::numbering::{GroupKind, Series, Settings, Status};
use beamcraft_host::control::Cancellation;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// State of the Numbering bench between frames.
pub(crate) struct Panel {
    /// Plate numbering series prefix and start number.
    pub(crate) plate_prefix: String,
    pub(crate) plate_start: String,
    /// Beam numbering series prefix and start number.
    pub(crate) beam_prefix: String,
    pub(crate) beam_start: String,
    /// Column numbering series prefix and start number.
    pub(crate) column_prefix: String,
    pub(crate) column_start: String,
    /// Assembly numbering series prefix and start number.
    pub(crate) assembly_prefix: String,
    pub(crate) assembly_start: String,
    /// Comparison tolerance in mm.
    pub(crate) tolerance: String,
    /// Whether to compare part names.
    pub(crate) compare_name: bool,
    /// Whether to compare holes.
    pub(crate) compare_holes: bool,
    /// Whether the interactive preview table window is open.
    pub(crate) preview_open: bool,
    /// Row currently highlighted in the preview table.
    pub(crate) selected_group: Option<usize>,
    /// Latest preview report.
    pub(crate) report: Option<NumberingPreview>,
    pub(super) preview_job: Option<Receiver<Result<NumberingPreview, ToolError>>>,
    pub(super) approve_job: Option<Receiver<Result<String, ToolError>>>,
    /// Last outcome or refusal message.
    pub(crate) note: Option<Result<String, String>>,
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self {
            plate_prefix: "PL".into(),
            plate_start: "1".into(),
            beam_prefix: "B".into(),
            beam_start: "1".into(),
            column_prefix: "C".into(),
            column_start: "1".into(),
            assembly_prefix: "A".into(),
            assembly_start: "1".into(),
            tolerance: "0.1".into(),
            compare_name: false,
            compare_holes: true,
            preview_open: false,
            selected_group: None,
            report: None,
            preview_job: None,
            approve_job: None,
            note: None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.preview_job.is_some() || self.approve_job.is_some()
    }

    fn settings(&self) -> Result<Settings, String> {
        let series = |label: &str, prefix: &str, start: &str| {
            let start = start
                .trim()
                .parse()
                .map_err(|_| format!("{label} series needs a numeric start."))?;
            Ok::<_, String>(Series {
                prefix: prefix.trim().to_owned(),
                start,
            })
        };
        let tolerance = self.tolerance.trim();
        let tolerance_mm = if tolerance.is_empty() {
            Settings::default().tolerance_mm
        } else {
            tolerance
                .parse::<f64>()
                .map_err(|_| format!("Tolerance \"{tolerance}\" is not a valid number."))?
        };
        if !tolerance_mm.is_finite() || tolerance_mm < 0.0 {
            return Err("Enter a non-negative tolerance in millimetres.".into());
        }
        Ok(Settings {
            plate: series("Plate", &self.plate_prefix, &self.plate_start)?,
            beam: series("Beam", &self.beam_prefix, &self.beam_start)?,
            column: series("Column", &self.column_prefix, &self.column_start)?,
            assembly: series("Assembly", &self.assembly_prefix, &self.assembly_start)?,
            tolerance_mm,
            compare_name: self.compare_name,
            compare_holes: self.compare_holes,
        })
    }
}

impl App {
    /// Reads the current proposal on a background worker and opens the preview table.
    pub(crate) fn numbering_preview(&mut self) {
        if self.source.read_only() || self.numbering.busy() {
            return;
        }
        let settings = match self.numbering.settings() {
            Ok(settings) => settings,
            Err(message) => {
                self.numbering.note = Some(Err(message));
                return;
            }
        };
        let store = self.source.store.clone();
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-numbering-preview".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    Ok(worker::preview_numbering_at(
                        &worker, store, settings, &control,
                    )?)
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.numbering.preview_job = Some(rx);
                self.numbering.note = None;
            }
            Err(_) => {
                self.numbering.note =
                    Some(Err("The numbering preview could not be started.".into()));
            }
        }
    }

    /// Applies the reviewed proposal on a background worker.
    pub(crate) fn numbering_approve(&mut self) {
        if self.source.read_only() {
            return;
        }
        if self.other_command_running() || self.numbering.busy() {
            self.numbering.note = Some(Err("Another command is running; wait for it.".into()));
            return;
        }
        let Some(report) = &self.numbering.report else {
            self.numbering.note = Some(Err("Generate a preview before applying numbering.".into()));
            return;
        };
        let settings = match self.numbering.settings() {
            Ok(settings) => settings,
            Err(message) => {
                self.numbering.note = Some(Err(message));
                return;
            }
        };
        let request = NumberingApproval {
            store: self.source.store.clone(),
            actor: self.source.actor.clone(),
            settings,
            preview_token: report.preview_token,
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-numbering-approve".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    let counts = worker::approve_numbering_at(&worker, request, &control)?;
                    let marks = counts.marks.unwrap_or_default();
                    let groups = counts.groups.unwrap_or_default();
                    Ok(format!(
                        "Numbering applied: {marks} mark(s) across {groups} group(s)."
                    ))
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.numbering.approve_job = Some(rx);
                self.numbering.note = None;
            }
            Err(_) => {
                self.numbering.note =
                    Some(Err("The numbering approval could not be started.".into()));
            }
        }
    }

    /// Highlights all parts belonging to preview group `index` in the 3D viewport.
    fn select_numbering_group(&mut self, index: usize) {
        let Some(group) = self
            .numbering
            .report
            .as_ref()
            .and_then(|r| r.groups.get(index))
            .cloned()
        else {
            return;
        };
        self.numbering.selected_group = Some(index);
        self.drop_grid_edit();

        let mut highlight_ids: Vec<String> = Vec::new();
        if group.kind == GroupKind::Assembly {
            for asm_id in &group.members {
                let asm_id = asm_id.to_string();
                if let Some(row) = self.assembly.list.iter().find(|a| a.id == asm_id) {
                    if let Some(main) = &row.main
                        && !highlight_ids.contains(main)
                    {
                        highlight_ids.push(main.clone());
                    }
                    for part in &row.parts {
                        if !highlight_ids.contains(part) {
                            highlight_ids.push(part.clone());
                        }
                    }
                }
            }
        } else {
            highlight_ids = group.members.iter().map(ToString::to_string).collect();
        }
        self.reset_part_properties();
        self.selected_many = highlight_ids.clone();
        if let Some(primary) = highlight_ids.first().cloned() {
            self.editor.select_id(primary);
            self.refresh_selection();
        }
    }

    /// Polls background preview and approval jobs for the Numbering bench.
    pub(crate) fn poll_numbering(&mut self) {
        if let Some(rx) = &self.numbering.preview_job {
            match rx.try_recv() {
                Ok(Ok(report)) => {
                    self.numbering.preview_job = None;
                    let summary = format!(
                        "Preview ready: {} group(s) · status: {}.",
                        report.groups.len(),
                        report.state.as_str()
                    );
                    self.numbering.selected_group = None;
                    self.numbering.report = Some(report);
                    self.numbering.preview_open = true;
                    self.numbering.note = Some(Ok(summary));
                }
                Ok(Err(err)) => {
                    self.numbering.preview_job = None;
                    self.numbering.note = Some(Err(err.to_string()));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.numbering.preview_job = None;
                }
            }
        }
        let Some(rx) = &self.numbering.approve_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(res) => res,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The numbering approval ended without a result.",
            )),
        };
        self.numbering.approve_job = None;
        match result {
            Ok(msg) => {
                self.numbering.note = Some(Ok(msg));
                self.numbering_preview();
                self.reload();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.numbering_preview();
                    self.reload();
                }
                self.numbering.note = Some(Err(error.to_string()));
            }
        }
    }

    /// Bottom action bar for `Bench::Numbering`.
    pub(crate) fn numbering_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.numbering.busy() || self.other_command_running();
        let done = crate::kit::actions(ui, "Generate preview", !busy, "Cancel", busy);
        if done.primary {
            self.numbering_preview();
        }
        if done.cancel {
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// Renders the Numbering inspector panel.
    pub(crate) fn numbering_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        use crate::theme::{self, Icon, Kind, Palette};
        let palette = Palette::current(ui);
        ui.set_max_width(ui.available_width());
        kit::type_header(ui, Icon::Numbering, "Numbering", |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(
                    ui,
                    Icon::Refresh,
                    "Generate preview",
                    !self.numbering.busy() && !self.other_command_running(),
                )
                .clicked()
                {
                    self.numbering_preview();
                }
            });
        });

        kit::section(ui, "num", "Comparison rules", true, |ui| {
            kit::prop_row(ui, "Compare holes", |ui| {
                ui.checkbox(&mut self.numbering.compare_holes, "Separate by holes");
            });
            kit::prop_row(ui, "Compare name", |ui| {
                ui.checkbox(&mut self.numbering.compare_name, "Separate by part name");
            });
            super::field(ui, "Tolerance, mm", &mut self.numbering.tolerance);
        });

        kit::section(ui, "num", "Numbering series", true, |ui| {
            let mut series_row = |label: &str, prefix: &mut String, start: &mut String| {
                kit::prop_row(ui, label, |ui| {
                    ui.horizontal(|ui| {
                        let prefix_width = ui.available_width() * 0.5;
                        ui.add(
                            egui::TextEdit::singleline(prefix)
                                .desired_width(prefix_width)
                                .hint_text("Prefix"),
                        );
                        ui.label(egui::RichText::new(":").color(palette.muted));
                        ui.add(
                            egui::TextEdit::singleline(start)
                                .desired_width(f32::INFINITY)
                                .hint_text("1"),
                        );
                    });
                });
            };
            series_row(
                "Plate",
                &mut self.numbering.plate_prefix,
                &mut self.numbering.plate_start,
            );
            series_row(
                "Beam",
                &mut self.numbering.beam_prefix,
                &mut self.numbering.beam_start,
            );
            series_row(
                "Column",
                &mut self.numbering.column_prefix,
                &mut self.numbering.column_start,
            );
            series_row(
                "Assembly",
                &mut self.numbering.assembly_prefix,
                &mut self.numbering.assembly_start,
            );
        });

        if let Some(report) = &self.numbering.report {
            kit::section(ui, "num", "Last preview", true, |ui| {
                kit::prop_info(ui, "Status", Some(report.state.as_str()), "—");
                let counts = format!(
                    "{} group(s) · {} marked · {} unmarked · {} differing",
                    report.groups.len(),
                    report.marked,
                    report.unmarked,
                    report.differing
                );
                kit::prop_info(ui, "Summary", Some(&counts), "—");
                kit::prop_row(ui, "", |ui| {
                    if theme::button(
                        ui,
                        Kind::Secondary,
                        "Open preview table",
                        !self.numbering.preview_open,
                    )
                    .clicked()
                    {
                        self.numbering.preview_open = true;
                    }
                });
            });
        }
    }

    /// Floating interactive preview table window: click any row to highlight it in 3D,
    /// then press Apply numbering at the bottom to store the marks.
    pub(crate) fn numbering_preview_window(&mut self, ctx: &egui::Context) {
        if !self.numbering.preview_open {
            return;
        }
        let mut open = self.numbering.preview_open;
        let mut clicked_row: Option<usize> = None;
        let mut apply = false;
        let mut close = false;
        let busy = self.numbering.busy() || self.other_command_running();

        crate::kit::tool_window("Numbering preview", &mut open, ctx)
            .resizable(true)
            .default_width(640.0)
            .default_height(420.0)
            .show(ctx, |ui| {
                let palette = crate::theme::Palette::current(ui);
                let Some(report) = self.numbering.report.as_ref() else {
                    ui.label("Run Generate preview to inspect proposed marks.");
                    return;
                };

                egui::Panel::bottom("numbering-preview-actions")
                    .frame(
                        egui::Frame::new()
                            .fill(palette.surface)
                            .inner_margin(egui::Margin::symmetric(0, 4)),
                    )
                    .show(ui, |ui| {
                        let has_groups = !report.groups.is_empty();
                        let done = crate::kit::actions(
                            ui,
                            "Apply numbering",
                            has_groups && !busy,
                            "Close",
                            busy,
                        );
                        apply = done.primary;
                        close = done.cancel;
                    });

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "Status: {}   ·   {} group(s)   ·   {} marked   ·   {} unmarked   ·   {} differing",
                            report.state.as_str(),
                            report.groups.len(),
                            report.marked,
                            report.unmarked,
                            report.differing
                        ))
                        .size(12.0)
                        .color(palette.text),
                    );
                });
                ui.label(
                    egui::RichText::new(
                        "Click any row below to highlight its parts or assemblies in the 3D view before applying.",
                    )
                    .size(11.0)
                    .color(palette.muted),
                );
                ui.add_space(4.0);
                ui.separator();

                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Grid::new("numbering-preview-table")
                            .num_columns(6)
                            .striped(true)
                            .spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                for h in ["Position", "Kind", "Qty", "Proposal", "Stored", "Details"]
                                {
                                    ui.label(
                                        egui::RichText::new(h)
                                            .size(11.0)
                                            .strong()
                                            .color(palette.muted),
                                    );
                                }
                                ui.end_row();

                                for (idx, g) in report.groups.iter().enumerate() {
                                    let selected = self.numbering.selected_group == Some(idx);
                                    let pos_resp = ui.selectable_label(
                                        selected,
                                        egui::RichText::new(&g.position).strong(),
                                    );
                                    let kind_resp = ui.selectable_label(selected, g.kind.as_str());
                                    let qty_resp =
                                        ui.selectable_label(selected, g.count.to_string());
                                    let status_color = if g.status == Status::Overlapping {
                                        palette.error
                                    } else {
                                        palette.text
                                    };
                                    let status_resp = ui.selectable_label(
                                        selected,
                                        egui::RichText::new(g.status.as_str()).color(status_color),
                                    );
                                    let stored_resp = ui.selectable_label(selected, g.stored.as_str());
                                    let desc_resp = ui.selectable_label(selected, &g.description);
                                    ui.end_row();
                                    if pos_resp.clicked()
                                        || kind_resp.clicked()
                                        || qty_resp.clicked()
                                        || status_resp.clicked()
                                        || stored_resp.clicked()
                                        || desc_resp.clicked()
                                    {
                                        clicked_row = Some(idx);
                                    }
                                }
                            });
                    });
            });

        self.numbering.preview_open = open && !close;
        if let Some(idx) = clicked_row {
            self.select_numbering_group(idx);
        }
        if apply {
            self.numbering_approve();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beamcraft_commands::part_creation::{NewPart, Outline, Shape};
    use beamcraft_engine::numbering_approval::{Currency, StoredStatus};
    use beamcraft_host::{revision::RevisionStore, storage::BlobStore};
    use std::time::{Duration, Instant};

    #[test]
    fn numbering_reviews_and_applies_a_proposal_without_the_cli() {
        let mut app = super::super::tests::headless().expect("a graphics adapter is required");
        let path = app
            .source
            .config_dir
            .as_ref()
            .unwrap()
            .join("numbering-store");
        std::fs::create_dir(&path).unwrap();
        app.source.store = path.clone();
        let worker = command::model_worker().unwrap();
        let control = command::control_for(Cancellation::default()).unwrap();
        let plate = worker::create_part_at(
            &worker,
            NewPart {
                store: path.clone(),
                actor: None,
                name: None,
                class: 0,
                material: None,
                plane: None,
                shape: Shape::Plate {
                    outline: Outline::Rectangle {
                        width_mm: 100.0,
                        length_mm: 200.0,
                    },
                    thickness_mm: 10.0,
                    thickness_side: None,
                },
            },
            &control,
        )
        .unwrap();
        let store = RevisionStore::new(BlobStore::new(&path).unwrap());
        let before = store.head().unwrap().unwrap();
        let poll = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while app.numbering.busy() && Instant::now() < deadline {
                app.poll_numbering();
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!app.numbering.busy(), "numbering did not finish");
        };

        app.numbering.plate_prefix = "П".into();
        app.numbering_preview();
        poll(&mut app);
        let preview = app.numbering.report.as_ref().unwrap();
        assert_eq!(preview.state, Currency::NotApproved);
        let group = preview.groups.first().unwrap();
        assert_eq!(group.position, "П1");
        assert_eq!(group.members, [plate.id]);
        assert_eq!(store.head().unwrap().unwrap().revision(), before.revision());

        app.numbering.plate_start = "9".into();
        app.numbering_approve();
        poll(&mut app);
        let refusal = app.numbering.note.as_ref().unwrap().as_ref().unwrap_err();
        assert!(
            refusal.contains("the model changed since the preview"),
            "{refusal}"
        );
        assert_eq!(store.head().unwrap().unwrap().revision(), before.revision());

        app.numbering.plate_start = "1".into();
        app.numbering_approve();
        poll(&mut app);
        let approved = app.numbering.report.as_ref().unwrap();
        assert_eq!(approved.state, Currency::Current);
        assert_eq!(approved.marked, 1);
        assert_eq!(approved.groups.first().unwrap().stored, StoredStatus::Same);
        assert_ne!(store.head().unwrap().unwrap().revision(), before.revision());
        std::fs::remove_dir_all(path).unwrap();
    }
}
