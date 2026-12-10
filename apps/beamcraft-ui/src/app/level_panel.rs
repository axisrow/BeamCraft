// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The levels bench: the levels of the displayed revision, a form that creates several levels
//! from one spacing expression, and one that edits the selected level, through the engine
//! commands. The list is the pinned `definitions` reply, so it follows every revision, undo and
//! redo included.

use super::App;
use crate::levels::{self, LevelForm, NewLevelsForm};
use crate::tools::{FormError, LevelChoice, ToolError};
use crate::{command, theme};
use beamcraft_commands::worker::EditLevel;
use egui::Ui;
use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// What a running command will report when it succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gesture {
    Create,
    Update,
    Delete,
}

impl Gesture {
    const fn done(self) -> &'static str {
        match self {
            Self::Create => "Levels created.",
            Self::Update => "Level updated.",
            Self::Delete => "Level deleted.",
        }
    }
}

type Job = Receiver<Result<usize, ToolError>>;

/// The state of the levels bench.
#[derive(Default)]
pub(super) struct LevelPanel {
    form: LevelForm,
    /// The new levels, shown when no level is selected.
    batch: NewLevelsForm,
    /// The identity of the level being edited; new levels otherwise.
    selected: Option<String>,
    selection: BTreeSet<String>,
    multiple: Option<MultipleLevels>,
    job: Option<(Gesture, Job)>,
    pub(super) note: Option<Result<String, String>>,
}

struct MultipleLevels {
    base: crate::props::RevisionStamp,
    original: Vec<LevelChoice>,
    form: LevelForm,
    baseline: LevelForm,
}

impl LevelPanel {
    pub(super) fn finish_bulk_edit(&mut self) {
        self.multiple = None;
    }

    pub(super) const fn running(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn selected_ids(&self) -> &BTreeSet<String> {
        &self.selection
    }

    fn select(&mut self, level: &LevelChoice) {
        self.form = LevelForm::of(level);
        self.selected = Some(level.id.clone());
        self.selection.clear();
        self.selection.insert(level.id.clone());
        self.multiple = None;
        self.note = None;
    }

    fn clear(&mut self) {
        self.form = LevelForm::default();
        self.selected = None;
        self.selection.clear();
        self.multiple = None;
    }
}

impl App {
    /// A click on a level's line in a section: the Levels panel opens on that level.
    pub(super) fn select_level(&mut self, id: &str) {
        self.select_level_with_modifier(id, false);
    }

    pub(super) fn select_level_with_modifier(&mut self, id: &str, toggle: bool) {
        let Some(level) = self
            .tools
            .definitions
            .levels
            .iter()
            .find(|level| level.id == id)
            .cloned()
        else {
            return;
        };
        self.set_bench(super::workbench::Bench::Levels);
        if toggle {
            let panel = &mut self.level_panel;
            if !panel.selection.remove(id) {
                panel.selection.insert(id.to_owned());
            }
            panel.selected = panel
                .selection
                .get(id)
                .or_else(|| panel.selection.first())
                .cloned();
            if let Some(selected) = panel.selected.as_ref().and_then(|id| {
                self.tools
                    .definitions
                    .levels
                    .iter()
                    .find(|level| level.id == *id)
            }) {
                panel.form = LevelForm::of(selected);
            }
            panel.multiple = None;
            panel.note = None;
        } else {
            self.level_panel.select(&level);
        }
    }

    fn selected_level(&self) -> Option<LevelChoice> {
        let id = self.level_panel.selected.as_ref()?;
        self.tools
            .definitions
            .levels
            .iter()
            .find(|level| &level.id == id)
            .cloned()
    }

    pub(super) fn level_panel(&mut self, ui: &mut Ui) {
        // An undo can remove the level being edited.
        let selected = self.selected_level();
        if selected.is_none() && self.level_panel.selected.is_some() {
            self.level_panel.clear();
        }
        let busy = self.other_command_running();
        crate::kit::type_box(ui, theme::Icon::Table, "Levels");
        let all = self.tools.definitions.levels.clone();
        if all.is_empty() {
            ui.label("No levels yet. Enter their elevations below.");
        }
        // The form below keeps its height; a new batch adds its preview.
        let footer = if selected.is_some() { 230.0 } else { 330.0 };
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("level-list")
            .max_height((ui.available_height() - footer).max(0.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for level in levels::sorted(&all) {
                    let chosen = self.level_panel.selection.contains(&level.id);
                    let row = format!("{}   {:+} mm", level.name, level.elevation_mm);
                    if ui.selectable_label(chosen, row).clicked() {
                        picked = Some((level.id.clone(), ui.input(|input| input.modifiers.ctrl)));
                    }
                }
            });
        if let Some((id, toggle)) = picked {
            self.select_level_with_modifier(&id, toggle);
        }
        ui.separator();
        if self.level_panel.selection.len() > 1 {
            self.multiple_level_properties(ui, &all, busy);
            return;
        }
        let selected = self.selected_level();
        match &selected {
            Some(level) => self.level_edit_form(ui, level, busy),
            None => self.new_levels_form(ui, &all, busy),
        }
    }

    fn multiple_level_properties(&mut self, ui: &mut Ui, all: &[LevelChoice], busy: bool) {
        if self.level_panel.multiple.is_none()
            && self.reload_job.is_none()
            && let Some(base) = self.props.head_stamp().cloned()
        {
            let original: Vec<_> = all
                .iter()
                .filter(|level| self.level_panel.selection.contains(&level.id))
                .cloned()
                .collect();
            if original.len() != self.level_panel.selection.len() {
                return;
            }
            if let Some(first) = original.first() {
                let mut form = LevelForm::of(first);
                if original.iter().any(|level| level.name != first.name) {
                    form.name.clear();
                }
                if original
                    .iter()
                    .any(|level| level.elevation_mm != first.elevation_mm)
                {
                    form.elevation.clear();
                }
                self.level_panel.multiple = Some(MultipleLevels {
                    base,
                    original,
                    baseline: form.clone(),
                    form,
                });
            }
        }
        let Some(edit) = &mut self.level_panel.multiple else {
            return;
        };
        let current = self.props.head_stamp() == Some(&edit.base);
        crate::kit::type_box(
            ui,
            theme::Icon::Table,
            &format!("{} levels selected", edit.original.len()),
        );
        let changed =
            edit.form.name != edit.baseline.name || edit.form.elevation != edit.baseline.elevation;
        ui.add_enabled_ui(current && !busy, |ui| {
            for (label, value, mixed) in [
                ("Name", &mut edit.form.name, edit.baseline.name.is_empty()),
                (
                    "Elevation (mm)",
                    &mut edit.form.elevation,
                    edit.baseline.elevation.is_empty(),
                ),
            ] {
                crate::kit::prop_text_edit(
                    ui,
                    label,
                    egui::TextEdit::singleline(value)
                        .hint_text(if mixed { "Mixed" } else { "" })
                        .char_limit(256),
                );
            }
            crate::kit::prop_check(ui, "Move attached parts", &mut edit.form.move_elements);
        });
        if !current && !busy && ui.button("Reload properties").clicked() {
            self.level_panel.multiple = None;
            self.reread();
            return;
        }
        let done = crate::kit::actions(ui, "Apply", changed && current, "Reset", busy);
        if done.cancel {
            edit.form = edit.baseline.clone();
        }
        if done.primary {
            let mut commands = Vec::new();
            for level in &edit.original {
                let mut form = LevelForm::of(level);
                form.move_elements = edit.form.move_elements;
                if edit.form.name != edit.baseline.name {
                    form.name.clone_from(&edit.form.name);
                }
                if edit.form.elevation != edit.baseline.elevation {
                    form.elevation.clone_from(&edit.form.elevation);
                }
                if form.differs(level) {
                    match form.prepare_update(
                        level,
                        &self.source.store,
                        self.source.actor.as_deref(),
                    ) {
                        Ok(edit) => {
                            commands.push(beamcraft_commands::worker::PropertyChange::Level(edit))
                        }
                        Err(error) => {
                            self.level_panel.note = Some(Err(error.to_string()));
                            return;
                        }
                    }
                }
            }
            let base = edit.base.manifest_digest.clone();
            let store = self.source.store.clone();
            self.level_panel.note = None;
            self.spawn_property_job(move |worker| {
                crate::command::commit_properties(worker, &store, base, commands)
            });
        }
    }

    /// The form of the selected level: its name and elevation, and Delete.
    fn level_edit_form(&mut self, ui: &mut Ui, level: &LevelChoice, busy: bool) {
        ui.add_enabled_ui(!busy, |ui| {
            crate::kit::prop_text_edit(
                ui,
                "Name",
                egui::TextEdit::singleline(&mut self.level_panel.form.name)
                    .hint_text("Level name")
                    .char_limit(256),
            );
            crate::kit::prop_text_edit(
                ui,
                "Elevation (mm)",
                egui::TextEdit::singleline(&mut self.level_panel.form.elevation)
                    .hint_text("0")
                    .char_limit(64),
            );
            ui.checkbox(
                &mut self.level_panel.form.move_elements,
                "Beams and columns on the level follow it",
            )
            .on_hover_text(
                "Axis ends of straight beams and columns at the old elevation move to the new \
                 one in the same undo step.",
            );
            if ui.button("Delete level").clicked() {
                let prepared =
                    levels::prepare_delete(level, &self.source.store, self.source.actor.as_deref());
                self.start_level(Gesture::Delete, prepared);
            }
        });
        let enabled = self.level_panel.form.differs(level);
        let done = crate::kit::actions(ui, "Apply changes", enabled, "New level", busy);
        if done.primary {
            let prepared = self.level_panel.form.prepare_update(
                level,
                &self.source.store,
                self.source.actor.as_deref(),
            );
            self.start_level(Gesture::Update, prepared);
        }
        if done.cancel {
            self.level_panel.note = None;
            self.level_panel.clear();
        }
    }

    /// The form of new levels: the elevations as a spacing expression, the names, and a preview
    /// of what Create makes.
    fn new_levels_form(&mut self, ui: &mut Ui, existing: &[LevelChoice], busy: bool) {
        ui.add_enabled_ui(!busy, |ui| {
            crate::kit::prop_text_edit(
                ui,
                "Elevations (mm)",
                egui::TextEdit::singleline(&mut self.level_panel.batch.elevations)
                    .hint_text("0 4*3000")
                    .char_limit(4096),
            );
            ui.small("The first elevation, then spacings: -1000 1000 6*3500.");
            crate::kit::prop_text_edit(
                ui,
                "Names",
                egui::TextEdit::singleline(&mut self.level_panel.batch.names)
                    .hint_text("Generated: Level 1, Level 2, …")
                    .char_limit(4096),
            );
            ui.small("Names separated by commas; the rest continue from the last one.");
        });
        let preview = if self.level_panel.batch.elevations.trim().is_empty() {
            None
        } else {
            Some(self.level_panel.batch.preview(existing))
        };
        match &preview {
            Some(Ok(rows)) => {
                ui.label(format!(
                    "{} new level{}:",
                    rows.len(),
                    if rows.len() == 1 { "" } else { "s" }
                ));
                egui::ScrollArea::vertical()
                    .id_salt("level-preview")
                    .max_height(110.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (name, elevation_mm) in rows.iter().rev() {
                            ui.small(format!("{name}   {elevation_mm:+} mm"));
                        }
                    });
            }
            Some(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            None => {}
        }
        let enabled = matches!(preview, Some(Ok(_)));
        let label = match &preview {
            Some(Ok(rows)) if rows.len() > 1 => "Create levels",
            _ => "Create level",
        };
        let done = crate::kit::actions(ui, label, enabled, "Close", busy);
        if done.primary {
            let prepared = self
                .level_panel
                .batch
                .prepare(&self.source.store, self.source.actor.as_deref());
            self.start_level(Gesture::Create, prepared);
        }
        if done.cancel {
            self.level_panel.note = None;
            self.set_bench(super::workbench::Bench::Select);
        }
    }
    fn start_level(&mut self, gesture: Gesture, prepared: Result<EditLevel, FormError>) {
        if self.other_command_running() {
            return;
        }
        let request = match prepared {
            Ok(request) => request,
            Err(error) => {
                self.level_panel.note = Some(Err(error.to_string()));
                return;
            }
        };
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("beamcraft-level".into())
            .spawn(move || {
                let _ = tx.send(
                    command::model_worker().and_then(|worker| levels::commit(&worker, request)),
                );
            }) {
            Ok(_) => {
                self.level_panel.job = Some((gesture, rx));
                self.level_panel.note = None;
            }
            Err(_) => {
                self.level_panel.note = Some(Err("The level command could not be started.".into()));
            }
        }
    }

    pub(super) fn poll_levels(&mut self) {
        let Some((gesture, rx)) = &self.level_panel.job else {
            return;
        };
        let gesture = *gesture;
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The level edit ended without a result.",
            )),
        };
        self.level_panel.job = None;
        match result {
            Ok(moved) => {
                if gesture == Gesture::Create {
                    self.level_panel.batch = NewLevelsForm::default();
                }
                if gesture != Gesture::Update {
                    self.level_panel.clear();
                }
                let note = match moved {
                    0 => gesture.done().to_owned(),
                    1 => format!("{} One beam or column followed it.", gesture.done()),
                    n => format!("{} {n} beams and columns followed it.", gesture.done()),
                };
                self.level_panel.note = Some(Ok(note));
                self.reload();
                self.refresh_status();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.reload();
                    self.refresh_status();
                }
                self.level_panel.note = Some(Err(error.to_string()));
            }
        }
    }
}
