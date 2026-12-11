// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Lists and edits read-only USD reference wrappers in the model.

use super::App;
use crate::command;
use crate::tools::{MAX_TEXT, ToolError};
use beamcraft_commands::reference::Summary;
use beamcraft_commands::worker::{
    EditReference, ReferenceEdit, ReferencePosition, ReferenceUnits, edit_reference_at,
    references_at,
};
use beamcraft_host::control::Cancellation;
use beamcraft_model::{id::ElementId, reference::UpAxis};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// State of the Reference Models bench between frames.
pub(crate) struct Panel {
    /// Source file path for `attach-reference --source`.
    pub(crate) source_path: String,
    /// Optional label for `attach-reference --name`.
    pub(crate) name: String,
    /// Translation `[X, Y, Z]` in mm for attach or move.
    pub(crate) translation: [String; 3],
    /// Plan rotation about Z in degrees (`--rotation-z-deg`).
    pub(crate) rotation_z_deg: String,
    /// Selected reference wrapper ID for move / units correction.
    pub(crate) selected_id: Option<ElementId>,
    /// `--meters-per-unit` for `correct-reference-units`.
    pub(crate) meters_per_unit: String,
    /// `--up-axis` (`Z` or `Y`) for `correct-reference-units`.
    pub(crate) up_axis: String,
    /// Attached reference wrappers in the head revision.
    pub(crate) list: Vec<Summary>,
    pub(super) list_job: Option<Receiver<Result<Vec<Summary>, ToolError>>>,
    pub(super) commit_job: Option<Receiver<Result<String, ToolError>>>,
    /// Last outcome or refusal message.
    pub(crate) note: Option<Result<String, String>>,
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self {
            source_path: String::new(),
            name: String::new(),
            translation: ["0".into(), "0".into(), "0".into()],
            rotation_z_deg: "0".into(),
            selected_id: None,
            meters_per_unit: "0.001".into(),
            up_axis: "Z".into(),
            list: Vec::new(),
            list_job: None,
            commit_job: None,
            note: None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.commit_job.is_some()
    }
}

fn parse_triple(parts: &[String; 3]) -> Result<[f64; 3], String> {
    let mut vals = [0.0f64; 3];
    for (slot, text) in vals.iter_mut().zip(parts) {
        let t = text.trim();
        let v = t
            .parse::<f64>()
            .map_err(|_| format!("Translation: \"{t}\" is not a valid number."))?;
        if !v.is_finite() {
            return Err("Translation: coordinates must be finite numbers.".into());
        }
        *slot = v;
    }
    Ok(vals)
}

impl Panel {
    fn position(&self) -> Result<ReferencePosition, String> {
        let translation_mm = parse_triple(&self.translation)?;
        let rotation = self.rotation_z_deg.trim();
        let rotation_deg = if rotation.is_empty() {
            0.0
        } else {
            rotation
                .parse::<f64>()
                .map_err(|_| format!("Rotation Z: \"{rotation}\" is not a valid number."))?
        };
        if !rotation_deg.is_finite() {
            return Err("Rotation Z: enter a finite number of degrees.".into());
        }
        Ok(ReferencePosition {
            translation_mm,
            rotation_deg,
        })
    }

    fn attachment(&self) -> Result<ReferenceEdit, String> {
        let source = self.source_path.trim();
        if source.is_empty() {
            return Err("Source file: choose or enter a local USD file path.".into());
        }
        let name = self.name.trim();
        if name.len() > MAX_TEXT {
            return Err(format!("Name: at most {MAX_TEXT} bytes."));
        }
        Ok(ReferenceEdit::Attach {
            source: source.to_owned(),
            name: (!name.is_empty()).then(|| name.to_owned()),
            position: self.position()?,
        })
    }

    fn unit_correction(&self, id: ElementId) -> Result<ReferenceEdit, String> {
        let value = self.meters_per_unit.trim();
        let meters_per_unit = value
            .parse::<f64>()
            .map_err(|_| format!("Meters per unit: \"{value}\" is not a valid number."))?;
        if !meters_per_unit.is_finite() || meters_per_unit <= 0.0 {
            return Err("Meters per unit: enter a positive number.".into());
        }
        let up_axis = UpAxis::parse(self.up_axis.trim()).ok_or("Choose Y up or Z up.")?;
        Ok(ReferenceEdit::Units {
            id,
            units: Some(ReferenceUnits {
                meters_per_unit,
                up_axis,
            }),
        })
    }
}

impl App {
    /// Reads the verified reference wrappers in the model worker.
    pub(crate) fn reference_load(&mut self) {
        if self.source.read_only() || self.reference.list_job.is_some() {
            return;
        }
        let store = self.source.store.clone();
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-references-list".into())
            .spawn(move || {
                let res = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    Ok(references_at(&worker, store, &control)?)
                })();
                let _ = tx.send(res);
            });
        if spawned.is_ok() {
            self.reference.list_job = Some(rx);
        }
    }

    /// Polls background reference listing and commit jobs.
    pub(crate) fn poll_reference(&mut self) {
        if let Some(rx) = &self.reference.list_job {
            match rx.try_recv() {
                Ok(Ok(list)) => {
                    self.reference.list_job = None;
                    if self.reference.selected_id.is_none()
                        && let Some(first) = list.first()
                    {
                        self.reference.selected_id = Some(first.id);
                        self.reference.translation = first.translation_mm.map(|v| format!("{v}"));
                    }
                    self.reference.list = list;
                }
                Ok(Err(err)) => {
                    self.reference.list_job = None;
                    if err.code != "NO_REVISION" {
                        self.reference.note = Some(Err(err.to_string()));
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.reference.list_job = None;
                }
            }
        }
        let Some(rx) = &self.reference.commit_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(res) => res,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The reference edit ended without a result.",
            )),
        };
        self.reference.commit_job = None;
        match result {
            Ok(msg) => {
                self.reference.note = Some(Ok(msg));
                self.reference_load();
                self.reload();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.reference_load();
                    self.reload();
                }
                self.reference.note = Some(Err(error.to_string()));
            }
        }
    }

    fn run_reference_edit(
        &mut self,
        prepared: Result<ReferenceEdit, String>,
        summary: &'static str,
    ) {
        if self.other_command_running() || self.reference.busy() {
            self.reference.note = Some(Err("Another command is running; wait for it.".into()));
            return;
        }
        let edit = match prepared {
            Ok(edit) => edit,
            Err(message) => {
                self.reference.note = Some(Err(message));
                return;
            }
        };
        let request = EditReference {
            store: self.source.store.clone(),
            actor: self.source.actor.clone(),
            edit,
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-reference-cmd".into())
            .spawn(move || {
                let res = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    edit_reference_at(&worker, request, &control)?;
                    Ok(summary.to_owned())
                })();
                let _ = tx.send(res);
            });
        match spawned {
            Ok(_) => {
                self.reference.commit_job = Some(rx);
                self.reference.note = None;
            }
            Err(_) => {
                self.reference.note =
                    Some(Err("The reference command could not be started.".into()));
            }
        }
    }

    /// Bottom action bar for `Bench::Reference`.
    pub(crate) fn reference_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.reference.busy() || self.other_command_running();
        let has_path = !self.reference.source_path.trim().is_empty();
        let done = crate::kit::actions(ui, "Attach reference", has_path, "Cancel", busy);
        if done.primary {
            self.run_reference_edit(
                self.reference.attachment(),
                "Read-only USD reference attached.",
            );
        }
        if done.cancel {
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// Renders the USD Reference Models inspector panel.
    pub(crate) fn reference_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        use crate::theme::{self, Icon, Palette};
        let palette = Palette::current(ui);
        ui.set_max_width(ui.available_width());
        kit::type_header(ui, Icon::Reference, "USD references", |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(
                    ui,
                    Icon::Refresh,
                    "Reload references",
                    !self.reference.busy() && self.reference.list_job.is_none(),
                )
                .clicked()
                {
                    self.reference_load();
                }
            });
        });

        let busy = self.reference.busy() || self.other_command_running();

        kit::section(ui, "ref", "Attach USD reference", true, |ui| {
            kit::prop_row(ui, "USD file", |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.reference.source_path)
                            .desired_width((ui.available_width() - 34.0).max(20.0))
                            .hint_text("path/to/model.usda"),
                    );
                    if theme::icon_button(ui, Icon::Folder, "Browse for a USD reference", !busy)
                        .clicked()
                    {
                        self.browse(ui.ctx(), super::Browse::Reference);
                    }
                });
            });
            super::field(ui, "Name", &mut self.reference.name);
            for (label, coord) in ["X, mm", "Y, mm", "Z, mm"]
                .into_iter()
                .zip(&mut self.reference.translation)
            {
                super::field(ui, label, coord);
            }
            super::field(ui, "Rotation Z, °", &mut self.reference.rotation_z_deg);
        });

        kit::section(ui, "ref", "Attached references", true, |ui| {
            if self.reference.list.is_empty() {
                kit::prop_row(ui, "Status", |ui| {
                    ui.label(
                        egui::RichText::new("No USD references attached.")
                            .size(11.0)
                            .color(palette.muted),
                    );
                });
            } else {
                let current_id = self.reference.selected_id;
                let current_label = self
                    .reference
                    .list
                    .iter()
                    .find(|r| Some(r.id) == current_id)
                    .map_or_else(
                        || "Select reference…".to_owned(),
                        |r| format!("{} ({} prims)", r.name, r.prim_count),
                    );
                let mut picked_coords = None;
                kit::prop_row(ui, "Reference", |ui| {
                    egui::ComboBox::from_id_salt("reference-select")
                        .width((ui.available_width() - kit::FIT).max(80.0))
                        .truncate()
                        .selected_text(current_label)
                        .show_ui(ui, |ui| {
                            for row in &self.reference.list {
                                let label = format!("{} ({} prims)", row.name, row.prim_count);
                                if ui
                                    .selectable_label(
                                        self.reference.selected_id == Some(row.id),
                                        label,
                                    )
                                    .clicked()
                                {
                                    self.reference.selected_id = Some(row.id);
                                    picked_coords = Some(row.translation_mm);
                                }
                            }
                        });
                });
                if let Some(coords) = picked_coords {
                    self.reference.translation = coords.map(|v| format!("{v}"));
                }

                if let Some(active) = self
                    .reference
                    .list
                    .iter()
                    .find(|r| Some(r.id) == self.reference.selected_id)
                    .cloned()
                {
                    kit::prop_info(ui, "ID", Some(&active.id.to_string()), "—");
                    kit::prop_info(ui, "Layer", Some(&active.layer), "—");
                    let info = format!(
                        "{} · {} prim(s) · units: {}",
                        active.format, active.prim_count, active.units_status
                    );
                    kit::prop_info(ui, "Source", Some(&info), "—");

                    kit::prop_row(ui, "Placement", |ui| {
                        if ui
                            .add_enabled(!busy, egui::Button::new("Move reference").small())
                            .clicked()
                        {
                            let edit =
                                self.reference
                                    .position()
                                    .map(|position| ReferenceEdit::Move {
                                        id: active.id,
                                        position,
                                    });
                            self.run_reference_edit(edit, "Reference placement updated.");
                        }
                    });

                    super::field(ui, "Meters per unit", &mut self.reference.meters_per_unit);
                    super::creation_panel::token_combo(
                        ui,
                        "ref-up-axis",
                        "Up axis",
                        &mut self.reference.up_axis,
                        &[("Z", "Z up"), ("Y", "Y up")],
                    );
                    kit::prop_row(ui, "Units", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(!busy, egui::Button::new("Apply units").small())
                                .clicked()
                            {
                                self.run_reference_edit(
                                    self.reference.unit_correction(active.id),
                                    "Reference units updated.",
                                );
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Reset units").small())
                                .clicked()
                            {
                                let edit = ReferenceEdit::Units {
                                    id: active.id,
                                    units: None,
                                };
                                self.run_reference_edit(Ok(edit), "Reference units cleared.");
                            }
                        });
                    });
                }
            }
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn reference_forms_produce_typed_placement_and_units() {
        let mut panel = Panel::empty();
        panel.source_path = " model.usda ".into();
        panel.name = "Native reference".into();
        panel.translation = ["100".into(), "-50".into(), "225".into()];
        panel.rotation_z_deg = "45".into();
        assert_eq!(
            panel.attachment().unwrap(),
            ReferenceEdit::Attach {
                source: "model.usda".into(),
                name: Some("Native reference".into()),
                position: ReferencePosition {
                    translation_mm: [100.0, -50.0, 225.0],
                    rotation_deg: 45.0
                },
            }
        );
        let id = ElementId::parse("019a7bf0-0000-7000-8000-000000000001").unwrap();
        assert_eq!(
            panel.unit_correction(id).unwrap(),
            ReferenceEdit::Units {
                id,
                units: Some(ReferenceUnits {
                    meters_per_unit: 0.001,
                    up_axis: UpAxis::Z
                }),
            }
        );
    }
}
