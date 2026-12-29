// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The Assemblies bench lists and edits assemblies through the model worker.

use super::App;
use crate::command;
use crate::edit::{Ray, pick_in};
use crate::tools::{MAX_TEXT, ToolError};
use beamcraft_commands::assembly::{AssemblyView, Edit};
use beamcraft_commands::worker::EditAssembly;
use beamcraft_host::control::Cancellation;
use beamcraft_model::id::ElementId;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// One assembly displayed by the bench.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssemblyRow {
    /// Assembly identity (UUIDv7).
    pub(crate) id: String,
    /// User label (`bim:name`).
    pub(crate) name: String,
    /// Parent assembly when nested (`part_of`).
    pub(crate) parent: Option<String>,
    /// Main part identity (`main`).
    pub(crate) main: Option<String>,
    /// Direct member part identities (`parts`).
    pub(crate) parts: Vec<String>,
}

impl From<AssemblyView> for AssemblyRow {
    fn from(row: AssemblyView) -> Self {
        Self {
            id: row.id.to_string(),
            name: row.name,
            parent: row.parent.map(|id| id.to_string()),
            main: row.main.map(|id| id.to_string()),
            parts: row.parts.into_iter().map(|id| id.to_string()).collect(),
        }
    }
}

/// State of the Assemblies bench between frames.
pub(crate) struct Panel {
    /// Name for a newly created assembly.
    pub(crate) name: String,
    /// Main part picked for a new assembly or for `set-main-part`.
    pub(crate) main_part: Option<String>,
    /// Additional parts picked to attach to the assembly.
    pub(crate) parts: Vec<String>,
    /// Selected existing assembly identity in the model list.
    pub(crate) selected_assembly: Option<String>,
    /// Target part identity for attach/detach/set-main on the selected assembly.
    pub(crate) target_part: String,
    /// Assemblies loaded from the store head.
    pub(crate) list: Vec<AssemblyRow>,
    pub(super) list_job: Option<Receiver<Result<Vec<AssemblyRow>, ToolError>>>,
    pub(super) commit_job: Option<Receiver<Result<String, ToolError>>>,
    /// Last outcome or refusal message.
    pub(crate) note: Option<Result<String, String>>,
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self {
            name: "Assembly 1".into(),
            main_part: None,
            parts: Vec::new(),
            selected_assembly: None,
            target_part: String::new(),
            list: Vec::new(),
            list_job: None,
            commit_job: None,
            note: None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.commit_job.is_some()
    }

    pub(crate) fn clear_picks(&mut self) {
        self.main_part = None;
        self.parts.clear();
        self.target_part.clear();
    }
}

fn assembly_id(text: &str) -> Result<ElementId, String> {
    ElementId::parse(text.trim()).map_err(|error| error.to_string())
}

impl App {
    /// Starts a read of the verified assembly hierarchy.
    pub(crate) fn assembly_load(&mut self) {
        if self.source.read_only() || self.assembly.list_job.is_some() {
            return;
        }
        let store = self.source.store.clone();
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-assemblies-list".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    let rows = beamcraft_commands::worker::assemblies_at(&worker, store, &control)?;
                    Ok(rows.into_iter().map(AssemblyRow::from).collect())
                })();
                let _ = tx.send(result);
            });
        if spawned.is_ok() {
            self.assembly.list_job = Some(rx);
        }
    }

    /// Polls the background `assemblies` listing and any running assembly command.
    pub(crate) fn poll_assembly(&mut self) {
        if let Some(rx) = &self.assembly.list_job {
            match rx.try_recv() {
                Ok(Ok(list)) => {
                    self.assembly.list_job = None;
                    if self.assembly.selected_assembly.is_none() {
                        self.assembly.selected_assembly = list.first().map(|a| a.id.clone());
                    } else if let Some(sel) = &self.assembly.selected_assembly
                        && !list.iter().any(|a| &a.id == sel)
                    {
                        self.assembly.selected_assembly = list.first().map(|a| a.id.clone());
                    }
                    self.assembly.list = list;
                }
                Ok(Err(err)) => {
                    self.assembly.list_job = None;
                    self.assembly.note = Some(Err(err.to_string()));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.assembly.list_job = None;
                }
            }
        }
        let Some(rx) = &self.assembly.commit_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(res) => res,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The assembly edit ended without a result.",
            )),
        };
        self.assembly.commit_job = None;
        match result {
            Ok(msg) => {
                self.assembly.note = Some(Ok(msg));
                self.assembly_load();
                self.reload();
            }
            Err(error) => {
                // A later edit in a sequence can be refused after earlier edits commit.
                self.assembly_load();
                self.reload();
                self.assembly.note = Some(Err(error.to_string()));
            }
        }
    }

    /// Handles a click in the viewport while on `Bench::Assembly`.
    pub(crate) fn assembly_click(&mut self, ray: Ray) {
        if self.other_command_running() || self.assembly.busy() {
            return;
        }
        let Some(loaded) = &self.loaded else {
            return;
        };
        let picked = match self.views.active_view() {
            _ if let Some((id, _)) = self.offered_part(ray) => Ok(Some(id)),
            Some(view) => beamcraft_engine::views::pick_visible(
                &loaded.snapshot,
                view,
                ray.origin,
                ray.direction,
                self.selection.filter(),
                false,
            )
            .map(|hit| hit.map(|part| part.element_id.to_string()))
            .map_err(|e| ToolError::local("PICK_REFUSED", e.to_string())),
            None => pick_in(&loaded.snapshot, &ray, self.selection.filter()),
        };
        match picked {
            Ok(Some(id)) => {
                self.assembly.target_part = id.clone();
                if self.assembly.main_part.is_none() {
                    self.assembly.main_part = Some(id);
                    self.assembly.note = Some(Ok(
                        "Main part picked. Click secondary parts to add, or Create assembly."
                            .into(),
                    ));
                } else if self.assembly.main_part.as_deref() != Some(id.as_str()) {
                    if let Some(pos) = self.assembly.parts.iter().position(|p| p == &id) {
                        self.assembly.parts.remove(pos);
                    } else {
                        self.assembly.parts.push(id);
                    }
                    self.assembly.note = Some(Ok(format!(
                        "Main part + {} secondary part(s) picked.",
                        self.assembly.parts.len()
                    )));
                }
            }
            Ok(None) => {
                self.assembly.note = Some(Err("No part was hit; click a model part.".into()));
            }
            Err(error) => self.assembly.note = Some(Err(error.to_string())),
        }
    }

    fn run_assembly_batch(&mut self, steps: Vec<Edit>, summary: String) {
        if self.other_command_running() || self.assembly.busy() {
            self.assembly.note = Some(Err("Another command is running; wait for it.".into()));
            return;
        }
        let store = self.source.store.clone();
        let actor = self.source.actor.clone();
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-assembly-edit".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    for edit in steps {
                        let control = command::control_for(Cancellation::default())?;
                        beamcraft_commands::worker::edit_assembly_at(
                            &worker,
                            EditAssembly {
                                store: store.clone(),
                                actor: actor.clone(),
                                edit,
                            },
                            &control,
                        )?;
                    }
                    Ok(summary)
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.assembly.commit_job = Some(rx);
                self.assembly.note = None;
            }
            Err(_) => {
                self.assembly.note = Some(Err("The assembly command could not be started.".into()));
            }
        }
    }

    /// What the assembly tool waits for next, for the status bar.
    pub(crate) fn assembly_prompt(&self) -> &'static str {
        if self.assembly.main_part.is_none() {
            "Click the main part of the assembly."
        } else {
            "Click secondary parts to add, or press Create assembly."
        }
    }

    /// Bottom action bar for `Bench::Assembly`.
    pub(crate) fn assembly_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.assembly.busy() || self.other_command_running();
        let done = crate::kit::actions(ui, "Create assembly", !busy, "Cancel", busy);
        if done.primary {
            self.start_create_assembly();
        }
        if done.cancel {
            self.assembly.clear_picks();
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    fn start_create_assembly(&mut self) {
        let mut prepare = || -> Result<(Vec<Edit>, String), String> {
            let label = self.assembly.name.trim().to_owned();
            if label.is_empty() {
                return Err("Name: enter a label for the assembly.".into());
            }
            if label.len() > MAX_TEXT {
                return Err(format!("Name: at most {MAX_TEXT} bytes."));
            }
            let id = beamcraft_host::ids::IdSource::system()
                .next_id()
                .map_err(|_| "No assembly identity could be made.")?;
            let raw = id.to_string();
            let assembly = assembly_id(&raw)?;
            let mut steps = vec![Edit::Create {
                id: assembly,
                name: label.clone(),
            }];
            if let Some(main) = self.assembly.main_part.as_deref() {
                let part = assembly_id(main)?;
                steps.push(Edit::Attach { assembly, part });
                steps.push(Edit::SetMain { assembly, part });
            }
            for secondary in &self.assembly.parts {
                steps.push(Edit::Attach {
                    assembly,
                    part: assembly_id(secondary)?,
                });
            }
            self.assembly.selected_assembly = Some(raw);
            self.assembly.clear_picks();
            Ok((steps, format!("Assembly \"{label}\" created.")))
        };
        match prepare() {
            Ok((steps, summary)) => self.run_assembly_batch(steps, summary),
            Err(error) => self.assembly.note = Some(Err(error)),
        }
    }

    fn run_assembly_edit(&mut self, result: Result<Edit, String>, summary: String) {
        match result {
            Ok(edit) => self.run_assembly_batch(vec![edit], summary),
            Err(error) => self.assembly.note = Some(Err(error)),
        }
    }

    /// Renders the Assemblies inspector panel.
    pub(crate) fn assembly_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        use crate::theme::{self, Icon, Kind, Palette};
        let palette = Palette::current(ui);
        ui.set_max_width(ui.available_width());
        kit::type_header(ui, Icon::Assembly, "Assemblies", |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(
                    ui,
                    Icon::Refresh,
                    "Reload assemblies",
                    !self.assembly.busy() && self.assembly.list_job.is_none(),
                )
                .clicked()
                {
                    self.assembly_load();
                }
            });
        });

        let busy = self.assembly.busy() || self.other_command_running();
        let selected_element = self.editor.selected().map(|s| s.id.clone());

        kit::section(ui, "asm", "Create assembly", true, |ui| {
            super::field(ui, "Name", &mut self.assembly.name);
            kit::prop_info(ui, "1. Main part", self.assembly.main_part.as_deref(), "—");
            let count_text = if self.assembly.parts.is_empty() {
                None
            } else {
                Some(format!("{} picked", self.assembly.parts.len()))
            };
            kit::prop_info(ui, "2. Secondary", count_text.as_deref(), "—");
            kit::prop_row(ui, "", |ui| {
                ui.horizontal(|ui| {
                    if let Some(sel) = selected_element.as_deref()
                        && ui
                            .add_enabled(!busy, egui::Button::new("Use selected").small())
                            .clicked()
                    {
                        self.assembly.main_part = Some(sel.to_owned());
                        self.assembly.target_part = sel.to_owned();
                    }
                    if ui
                        .add_enabled(
                            !busy
                                && (self.assembly.main_part.is_some()
                                    || !self.assembly.parts.is_empty()),
                            egui::Button::new("Clear picks").small(),
                        )
                        .clicked()
                    {
                        self.assembly.clear_picks();
                    }
                });
            });
        });

        kit::section(ui, "asm", "Numbering series", true, |ui| {
            super::field(ui, "Assembly prefix", &mut self.numbering.assembly_prefix);
            super::field(ui, "Start number", &mut self.numbering.assembly_start);
        });

        kit::section(ui, "asm", "Assemblies in model", true, |ui| {
            if self.assembly.list.is_empty() {
                kit::prop_row(ui, "Status", |ui| {
                    ui.label(
                        egui::RichText::new("No assemblies in model yet.")
                            .size(11.0)
                            .color(palette.muted),
                    );
                });
            } else {
                let current_id = self.assembly.selected_assembly.clone().unwrap_or_default();
                let current_label = self
                    .assembly
                    .list
                    .iter()
                    .find(|a| a.id == current_id)
                    .map_or_else(
                        || "Select assembly…".to_owned(),
                        |a| format!("{} ({} parts)", a.name, a.parts.len()),
                    );
                kit::prop_row(ui, "Assembly", |ui| {
                    egui::ComboBox::from_id_salt("assembly-select")
                        .width((ui.available_width() - kit::FIT).max(80.0))
                        .truncate()
                        .selected_text(current_label)
                        .show_ui(ui, |ui| {
                            for row in &self.assembly.list {
                                let text = format!("{} ({} parts)", row.name, row.parts.len());
                                ui.selectable_value(
                                    &mut self.assembly.selected_assembly,
                                    Some(row.id.clone()),
                                    text,
                                );
                            }
                        });
                });

                if let Some(active) = self
                    .assembly
                    .list
                    .iter()
                    .find(|a| Some(&a.id) == self.assembly.selected_assembly.as_ref())
                    .cloned()
                {
                    kit::prop_info(ui, "ID", Some(&active.id), "—");
                    kit::prop_info(ui, "Main part", active.main.as_deref(), "Not set");
                    let members_summary = format!("{} part(s)", active.parts.len());
                    kit::prop_info(ui, "Parts", Some(&members_summary), "0");
                    if !active.parts.is_empty() {
                        kit::prop_row(ui, "", |ui| {
                            if ui.button("Highlight in view").clicked() {
                                self.select_assembly_row(&active);
                            }
                        });
                    }

                    if self.assembly.target_part.is_empty()
                        && let Some(sel) = selected_element.as_deref()
                    {
                        self.assembly.target_part = sel.to_owned();
                    }
                    super::field(ui, "Part ID", &mut self.assembly.target_part);

                    kit::prop_row(ui, "Membership", |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !busy && !self.assembly.target_part.trim().is_empty(),
                                    egui::Button::new("Attach").small(),
                                )
                                .clicked()
                            {
                                let edit = (|| {
                                    Ok(Edit::Attach {
                                        assembly: assembly_id(&active.id)?,
                                        part: assembly_id(&self.assembly.target_part)?,
                                    })
                                })();
                                self.run_assembly_edit(edit, "Part attached to assembly.".into());
                            }
                            if ui
                                .add_enabled(
                                    !busy && !self.assembly.target_part.trim().is_empty(),
                                    egui::Button::new("Set main").small(),
                                )
                                .clicked()
                            {
                                let edit = (|| {
                                    Ok(Edit::SetMain {
                                        assembly: assembly_id(&active.id)?,
                                        part: assembly_id(&self.assembly.target_part)?,
                                    })
                                })();
                                self.run_assembly_edit(edit, "Assembly main part updated.".into());
                            }
                            if ui
                                .add_enabled(
                                    !busy && !self.assembly.target_part.trim().is_empty(),
                                    egui::Button::new("Detach").small(),
                                )
                                .clicked()
                            {
                                let edit = assembly_id(&self.assembly.target_part)
                                    .map(|part| Edit::Detach { part });
                                self.run_assembly_edit(edit, "Part detached from assembly.".into());
                            }
                        });
                    });

                    kit::prop_row(ui, "Dissolve", |ui| {
                        if theme::button(ui, Kind::Secondary, "Explode assembly", !busy).clicked() {
                            let edit = assembly_id(&active.id).map(|id| Edit::Explode { id });
                            self.run_assembly_edit(
                                edit,
                                format!("Assembly \"{}\" exploded.", active.name),
                            );
                        }
                    });
                }
            }
        });
    }
}
