// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Grid placement and editing. Display endpoints arrive with the pinned snapshot.

use super::{App, workbench::Bench};
use crate::command;
use crate::grid::{DrawAction, FamilyForm, GridForm, GridProperties, GridScene};
use crate::theme::{self, Palette};
use crate::tools::ToolError;
use beamcraft_commands::worker::EditGrid;
use beamcraft_model::grid_edit::GridFamilyId;
use egui::Ui;
use std::sync::mpsc::{self, TryRecvError};

pub(super) struct GridEdit {
    pub(super) id: String,
    original: crate::grid::GridForm,
    editable: bool,
    stale: bool,
    source: Option<beamcraft_model::grid::Grid>,
    pub(super) selected: Vec<String>,
    multiple: Option<MultipleGrids>,
}

struct MultipleGrids {
    base: crate::props::RevisionStamp,
    original: Vec<GridProperties>,
    fields: Vec<GridField>,
}

struct GridField {
    label: &'static str,
    value_of: fn(&mut GridForm) -> &mut String,
    value: String,
    mixed: bool,
    edited: bool,
}

impl MultipleGrids {
    fn new(base: crate::props::RevisionStamp, mut original: Vec<GridProperties>) -> Option<Self> {
        type Field = (&'static str, fn(&mut GridForm) -> &mut String);
        let frame: [Field; 4] = [
            ("Name", |grid| &mut grid.name),
            ("Origin X (mm)", |grid| {
                let [x, _] = &mut grid.origin;
                x
            }),
            ("Origin Y (mm)", |grid| {
                let [_, y] = &mut grid.origin;
                y
            }),
            ("Rotation (degrees)", |grid| &mut grid.rotation),
        ];
        let regular: [Field; 8] = [
            ("U coordinates (mm)", |grid| &mut grid.u.expression),
            ("U labels", |grid| &mut grid.u.labels),
            ("U line start (mm)", |grid| {
                let [start, _] = &mut grid.u.span;
                start
            }),
            ("U line end (mm)", |grid| {
                let [_, end] = &mut grid.u.span;
                end
            }),
            ("V coordinates (mm)", |grid| &mut grid.v.expression),
            ("V labels", |grid| &mut grid.v.labels),
            ("V line start (mm)", |grid| {
                let [start, _] = &mut grid.v.span;
                start
            }),
            ("V line end (mm)", |grid| {
                let [_, end] = &mut grid.v.span;
                end
            }),
        ];
        let all_regular = original.iter().all(|grid| grid.editable);
        let (first, others) = original.split_first_mut()?;
        let fields = frame
            .into_iter()
            .chain(regular.into_iter().filter(|_| all_regular))
            .map(|(label, value_of)| {
                let value = value_of(&mut first.form).clone();
                let mixed = others
                    .iter_mut()
                    .any(|grid| *value_of(&mut grid.form) != value);
                GridField {
                    label,
                    value_of,
                    value: if mixed { String::new() } else { value },
                    mixed,
                    edited: false,
                }
            })
            .collect();
        Some(Self {
            base,
            original,
            fields,
        })
    }
}

/// One text property of the grid form as a table row, with a muted hint while it is empty.
fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) {
    crate::kit::prop_text_edit(
        ui,
        label,
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .char_limit(4096),
    );
}

fn family(ui: &mut Ui, title: &str, form: &mut FamilyForm, hint: &str) {
    crate::kit::section(ui, "grid", title, true, |ui| {
        field(
            ui,
            "Coordinates (mm)",
            &mut form.expression,
            "Start coordinate, then spacings",
        );
        if let Ok((_, positions)) =
            beamcraft_model::grid::parse_grid_expression(form.expression.trim())
        {
            ui.label(egui::RichText::new(format!("{} axes", positions.len())).small());
        }
        ui.label(
            egui::RichText::new("First position, then positive spacings; N*D repeats a spacing.")
                .small(),
        );
        field(ui, "Labels", &mut form.labels, hint);
        ui.label(
                egui::RichText::new("Missing labels continue from the last one. Extra labels are unused. Leave blank for automatic labels.")
                    .small(),
            );
        crate::kit::fold(ui, title, "Line limits", false, |ui| {
            let [start, end] = &mut form.span;
            field(ui, "Line start (mm)", start, "Automatic");
            field(ui, "Line end (mm)", end, "Automatic");
        });
    });
}

impl App {
    /// Leaves the edit of a selected grid. The form held that grid's values, its line limits
    /// too, so it goes back to a new grid's defaults: a grid created next must not inherit
    /// another grid's limits (a small grid took the large one's 50 m lines).
    pub(super) fn drop_grid_edit(&mut self) {
        if self.grid_edit.take().is_some() {
            self.grid_form = crate::grid::GridForm::default();
            self.grid_line = crate::grid::DrawLineForm::default();
        }
    }

    pub(super) fn select_grid(&mut self, id: &str) {
        let Some(grid) = self.grid_scene.get(id).cloned() else {
            return;
        };
        self.invalidate_select();
        self.clear_multi_selection();
        self.editor.deselect();
        self.props.clear();
        self.set_bench(Bench::Select);
        self.beam_mode = false;
        self.beam.reset();
        self.ghost_end = None;
        self.clear_ghost();
        self.grid_form = grid.form.clone();
        self.grid_line = crate::grid::DrawLineForm::default();
        self.grid_drawn = !grid.editable;
        self.grid_edit = Some(GridEdit {
            selected: vec![grid.id.clone()],
            multiple: None,
            id: grid.id,
            original: grid.form,
            editable: grid.editable,
            stale: false,
            source: self
                .grid_scene
                .query_grids
                .iter()
                .find(|g| g.id.to_string() == id)
                .cloned(),
        });
        self.grid_note = None;
    }

    pub(super) fn toggle_selected_grid(&mut self, id: &str) {
        let Some(grid) = self.grid_edit.as_ref() else {
            self.select_grid(id);
            return;
        };
        let mut ids = grid.selected.clone();
        if let Some(index) = ids.iter().position(|selected| selected == id) {
            ids.remove(index);
        } else {
            ids.push(id.to_owned());
        }
        if let Some(primary) = ids.last() {
            self.select_grid(primary);
            if let Some(grid) = &mut self.grid_edit {
                grid.selected = ids;
            }
        } else {
            self.drop_grid_edit();
        }
    }

    pub(super) fn finish_grid_bulk_edit(&mut self) {
        if let Some(edit) = &mut self.grid_edit {
            edit.multiple = None;
        }
    }

    fn multiple_grid_properties(&mut self, ui: &mut Ui) {
        let busy = self.other_command_running();
        let Some(edit) = &mut self.grid_edit else {
            return;
        };
        if edit.multiple.is_none()
            && self.reload_job.is_none()
            && let Some(base) = self.props.head_stamp().cloned()
        {
            let originals: Vec<_> = edit
                .selected
                .iter()
                .filter_map(|id| self.grid_scene.get(id).cloned())
                .collect();
            if originals.len() == edit.selected.len() {
                edit.multiple = MultipleGrids::new(base, originals);
            }
        }
        let Some(multiple) = &mut edit.multiple else {
            return;
        };
        let current = self.props.head_stamp() == Some(&multiple.base);
        crate::kit::type_box(
            ui,
            theme::Icon::Grid,
            &format!("{} grids selected", multiple.original.len()),
        );
        ui.add_enabled_ui(current && !busy, |ui| {
            for field in &mut multiple.fields {
                crate::kit::mark_next_changed(ui, field.edited);
                field.edited |= crate::kit::prop_text_edit(
                    ui,
                    field.label,
                    egui::TextEdit::singleline(&mut field.value)
                        .hint_text(if field.mixed && !field.edited {
                            "Mixed"
                        } else {
                            ""
                        })
                        .char_limit(4096),
                )
                .changed();
            }
        });
        if !current && !busy && ui.button("Reload properties").clicked() {
            edit.multiple = None;
            self.reread();
            return;
        }
        let done = crate::kit::actions(
            ui,
            "Apply",
            current && multiple.fields.iter().any(|field| field.edited),
            "Reset",
            busy,
        );
        if done.cancel {
            edit.multiple = None;
            return;
        }
        if done.primary {
            let mut commands = Vec::new();
            for grid in &multiple.original {
                let mut form = grid.form.clone();
                for field in multiple.fields.iter().filter(|field| field.edited) {
                    (field.value_of)(&mut form).clone_from(&field.value);
                }
                if form == grid.form {
                    continue;
                }
                let actor = self.source.actor.as_deref();
                let store = &self.source.store;
                let prepared = if grid.editable {
                    form.prepare_update(&grid.form, &grid.id, store, actor)
                } else {
                    form.prepare_properties(&grid.form, &grid.id, store, actor)
                };
                match prepared {
                    Ok(edit) => {
                        commands.push(beamcraft_commands::worker::PropertyChange::Grid(edit))
                    }
                    Err(error) => {
                        self.props_note = Some(Err(error.to_string()));
                        return;
                    }
                }
            }
            let base = multiple.base.manifest_digest.clone();
            let store = self.source.store.clone();
            self.spawn_property_job(move |worker| {
                crate::command::commit_properties(worker, &store, base, commands)
            });
        }
    }

    pub(super) fn grid_line_start_point(&self) -> Option<[f64; 3]> {
        (self.grid_line.click == Some(true))
            .then(|| self.grid_line.points.first())
            .flatten()
            .and_then(|[x, y]| {
                Some([
                    x.trim().parse().ok()?,
                    y.trim().parse().ok()?,
                    self.tools.plane.map_or(0.0, |p| p.origin()[2]),
                ])
            })
    }

    /// Where a grid-line pick lands: the ground point under `ray`, snapped like placement, and
    /// the snap kind it took. `Err` names why there is no point.
    pub(super) fn grid_line_hit(
        &self,
        ray: crate::edit::Ray,
    ) -> Result<([f64; 3], Option<beamcraft_engine::query::pick::SnapKind>), String> {
        use beamcraft_engine::query::pick::SnapKind;
        let point = super::ground_point(&ray).ok_or("Aim at the horizontal grid plane.")?;
        let kinds = self.selection.snap_kinds();
        let from = self.grid_line_start_point().map(|p| [p[0], p[1], point[2]]);
        let Some(loaded) = self.loaded.as_ref().filter(|_| !kinds.is_empty()) else {
            return self
                .constrain_creation(point, None, ray, false)
                .map_err(|e| e.to_string());
        };
        let grids = if self.grids_shown() {
            self.grid_scene.query_grids.as_slice()
        } else {
            &[]
        };
        let context = beamcraft_engine::query::pick::SnapContext {
            grids,
            member_axes: &self.grid_scene.member_axes,
            sources: self.selection.snap_sources(),
            nearest: self.selection.snap_nearest,
            from,
            ..Default::default()
        };
        for discrete in [true, false] {
            let kinds = kinds
                .iter()
                .copied()
                .filter(|kind| {
                    matches!(kind, SnapKind::Axis | SnapKind::Edge | SnapKind::GridLine) != discrete
                })
                .collect::<Vec<_>>();
            if kinds.is_empty() {
                continue;
            }
            let query = beamcraft_engine::query::pick::SnapQuery {
                point_mm: point,
                radius_mm: 100.0,
                kinds,
                max_hits: 1,
            };
            let result = beamcraft_engine::query::pick::snap_with_context(
                &loaded.snapshot,
                &query,
                &context,
            )
            .map_err(|error| error.to_string())?;
            if let Some(hit) = result.candidates.first() {
                return self
                    .constrain_creation(hit.point_world_mm, Some(hit.kind), ray, false)
                    .map_err(|e| e.to_string());
            }
        }
        self.constrain_creation(point, None, ray, false)
            .map_err(|e| e.to_string())
    }

    pub(super) fn accept_grid_point(&mut self, point: [f64; 3]) {
        // A grid line is plan-only. Snap supplies XY; height never becomes grid data.
        let index = usize::from(self.grid_line.click == Some(true));
        if let Some(endpoint) = self.grid_line.points.get_mut(index) {
            *endpoint = [point[0].to_string(), point[1].to_string()];
        }
        self.grid_line.click = if index == 0 { Some(true) } else { None };
        // The end point is all a drawn line needs: it is saved at once.
        if index == 1 {
            self.start_grid();
        }
    }

    /// What grid-line picking waits for next, for the status bar.
    pub(crate) fn grid_prompt(&self) -> Option<&'static str> {
        self.grid_line.click.map(|second| {
            if second {
                "Pick the end point: the line is saved at once."
            } else {
                "Pick the start point. Esc cancels picking."
            }
        })
    }

    pub(super) fn place_grid_line(&mut self, ray: crate::edit::Ray) {
        if self.other_command_running() {
            return;
        }
        let point = match self.grid_line_hit(ray) {
            Ok((point, _)) => point,
            Err(error) => {
                self.grid_note = Some(Err(error));
                return;
            }
        };
        self.accept_grid_point(point);
    }

    fn drawn_line_fields(&mut self, ui: &mut Ui, editing: bool) {
        if editing {
            egui::ComboBox::from_id_salt("grid-line-action")
                .selected_text(match self.grid_line.action {
                    DrawAction::Properties => "Grid properties",
                    DrawAction::Reshape => "Reshape line",
                    DrawAction::Relabel => "Relabel line",
                    DrawAction::Remove => "Remove line",
                    DrawAction::Draw => "Add line",
                })
                .show_ui(ui, |ui| {
                    for (action, label) in [
                        (DrawAction::Properties, "Grid properties"),
                        (DrawAction::Draw, "Add line"),
                        (DrawAction::Reshape, "Reshape line"),
                        (DrawAction::Relabel, "Relabel line"),
                        (DrawAction::Remove, "Remove line"),
                    ] {
                        ui.selectable_value(&mut self.grid_line.action, action, label);
                    }
                });
            if !matches!(
                self.grid_line.action,
                DrawAction::Draw | DrawAction::Properties
            ) {
                let selected = self.grid_scene.query_grids.iter().find(|g| {
                    self.grid_edit
                        .as_ref()
                        .is_some_and(|e| e.id == g.id.to_string())
                });
                let axis_label = selected
                    .and_then(|grid| beamcraft_engine::grid_query::segments(grid).ok())
                    .and_then(|lines| {
                        lines
                            .into_iter()
                            .find(|line| line.axis_id.to_string() == self.grid_line.axis)
                    })
                    .map_or_else(|| "Choose axis".into(), |line| line.label);
                egui::ComboBox::from_id_salt("grid-line-axis")
                    .selected_text(axis_label)
                    .show_ui(ui, |ui| {
                        if let Some(grid) = selected
                            && let Ok(lines) = beamcraft_engine::grid_query::segments(grid)
                        {
                            for line in lines {
                                if ui
                                    .selectable_value(
                                        &mut self.grid_line.axis,
                                        line.axis_id.to_string(),
                                        &line.label,
                                    )
                                    .clicked()
                                {
                                    self.grid_line.label = line.label;
                                    self.grid_line.points = [line.start, line.end].map(|p| {
                                        beamcraft_engine::grid_query::local_to_world(grid, p)
                                            .map(|n| n.to_string())
                                    });
                                }
                            }
                        }
                    });
            }
        }
        if self.grid_line.action == DrawAction::Draw {
            ui.horizontal(|ui| {
                ui.label("Family");
                ui.selectable_value(&mut self.grid_line.family, GridFamilyId::U, "U");
                ui.selectable_value(&mut self.grid_line.family, GridFamilyId::V, "V");
            });
        }
        if matches!(
            self.grid_line.action,
            DrawAction::Draw | DrawAction::Relabel
        ) {
            field(ui, "Axis label", &mut self.grid_line.label, "D1");
        }
        if matches!(
            self.grid_line.action,
            DrawAction::Draw | DrawAction::Reshape
        ) {
            for (name, point) in ["Start", "End"].into_iter().zip(&mut self.grid_line.points) {
                ui.label(format!("{name} · world XY (mm)"));
                for (label, value) in ["X", "Y"].into_iter().zip(point) {
                    field(ui, label, value, "0");
                }
            }
            if ui.button("Pick two points in view").clicked() {
                self.grid_line.click = Some(false);
                self.beam_mode = false;
            }
            if self.grid_line.click.is_some() && ui.button("Cancel picking").clicked() {
                self.grid_line.click = None;
            }
        }
    }

    pub(super) fn sync_grid_selection(&mut self) {
        let Some(edit) = &mut self.grid_edit else {
            self.grid_refresh_edit = false;
            return;
        };
        let Some(grid) = self.grid_scene.get(&edit.id) else {
            self.drop_grid_edit();
            self.grid_refresh_edit = false;
            self.grid_note = Some(Err("The selected grid is no longer available.".into()));
            return;
        };
        let source = self
            .grid_scene
            .query_grids
            .iter()
            .find(|g| g.id.to_string() == edit.id)
            .cloned();
        let own_refresh = std::mem::take(&mut self.grid_refresh_edit);
        if self.grid_drawn && source != edit.source && !own_refresh {
            edit.stale = true;
        } else if own_refresh || self.grid_form == edit.original && !edit.stale {
            self.grid_form = grid.form.clone();
            edit.original = grid.form.clone();
            edit.source = source;
            edit.stale = false;
        } else {
            edit.stale = grid.form != edit.original;
        }
        edit.editable = grid.editable;
    }

    pub(super) fn grid_framing(&self, summary: &crate::scene::SceneSummary) -> ([f32; 3], f32) {
        if self.grids_shown() {
            self.grid_scene.framing(summary)
        } else {
            summary.framing()
        }
    }

    pub(super) fn apply_grids(&mut self, grids: Result<GridScene, ToolError>) {
        match grids {
            Ok(scene) => self.grid_scene = scene,
            Err(error) => {
                // The guides the window already shows stay: a transient CLI failure must not
                // wipe them or reframe the view onto the shrunken framing (issue 562 item 50,
                // review). The failure is reported on its own.
                self.grid_note = Some(Err(error.to_string()));
            }
        }
    }

    pub(super) fn grid_panel(&mut self, ui: &mut Ui) {
        if self
            .grid_edit
            .as_ref()
            .is_some_and(|edit| edit.selected.len() > 1)
        {
            self.multiple_grid_properties(ui);
            return;
        }
        let busy = self.other_command_running();
        let editing = self.grid_edit.is_some();
        let editable = self
            .grid_edit
            .as_ref()
            .is_none_or(|edit| edit.editable && !edit.stale);
        let changed = self
            .grid_edit
            .as_ref()
            .is_none_or(|edit| edit.original != self.grid_form);
        let drawn = self.grid_drawn;
        let line_editable = self.grid_edit.as_ref().is_none_or(|e| !e.stale);
        egui::Panel::bottom("grid-actions")
            .min_size(
                crate::kit::ACTION_BAR_HEIGHT
                    + if editing {
                        crate::kit::ROW_HEIGHT + crate::kit::SPACE_S
                    } else {
                        0.0
                    },
            )
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 4)))
            .show(ui, |ui| {
                let done = crate::kit::actions(
                    ui,
                    if editing {
                        "Apply changes"
                    } else {
                        "Create grid"
                    },
                    if drawn {
                        line_editable
                    } else {
                        editable && changed
                    },
                    "Cancel",
                    busy || self.grid_job.is_some(),
                );
                if done.primary {
                    self.start_grid();
                }
                // An existing grid is deleted from the panel itself, not only with the Delete key.
                if editing {
                    ui.horizontal(|ui| {
                        let free = !busy && self.grid_job.is_none() && editable;
                        if theme::button(ui, theme::Kind::Secondary, "Delete grid", free)
                            .on_hover_text("Delete this grid (Ctrl+Z restores it)")
                            .clicked()
                        {
                            self.delete_selection();
                        }
                    });
                }
                if done.cancel {
                    self.grid_edit = None;
                    self.grid_line = crate::grid::DrawLineForm::default();
                    self.grid_form = crate::grid::GridForm::default();
                    self.grid_note = None;
                    self.set_bench(Bench::Select);
                }
            });
        egui::ScrollArea::vertical()
            .id_salt("grid-form")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                crate::kit::type_box(
                    ui,
                    theme::Icon::Grid,
                    if editing { "Grid" } else { "New grid" },
                );
                if self.grid_edit.as_ref().is_some_and(|edit| edit.stale) {
                    ui.colored_label(Palette::current(ui).error, "This grid changed while you were editing. Select it again before applying changes.");
                }
                // The kind is chosen once, when the grid is made: a regular grid (positions by
                // spacing) and a drawn grid (lines one by one) never convert into each other, so an
                // existing grid opens in its own kind's tools, never in the other's, which the engine
                // would refuse.
                if !editing {
                    crate::kit::prop_choice(
                        ui,
                        "grid-kind",
                        "Kind",
                        &mut self.grid_drawn,
                        &[(false, "Regular grid"), (true, "Drawn grid")],
                    );
                }
                ui.add_space(8.0);
                ui.add_enabled_ui(!busy && (editable || drawn && line_editable), |ui| {
                    if !drawn || !editing || self.grid_line.action == DrawAction::Properties {
                        field(ui, "Name", &mut self.grid_form.name, "Grid name");
                    }
                    if drawn {
                        self.drawn_line_fields(ui, editing);
                    } else {
                        family(ui, "U family · X positions", &mut self.grid_form.u, "1 2 3");
                        family(ui, "V family · Y positions", &mut self.grid_form.v, "A B C");
                    }
                    if !drawn || !editing || self.grid_line.action == DrawAction::Properties {
                        crate::kit::section(ui, "grid", "Position", false, |ui| {
                            field(ui, "Origin X (mm)", &mut self.grid_form.origin[0], "0");
                            field(ui, "Origin Y (mm)", &mut self.grid_form.origin[1], "0");
                            field(ui, "Rotation (degrees)", &mut self.grid_form.rotation, "0");
                        });
                    }
                });
            });
        // Its outcome is told in the status bar (`App::status_note`).
    }

    fn start_grid(&mut self) {
        if self.other_command_running() {
            return;
        }
        self.grid_line.click = None;
        let prepared = if self.grid_drawn {
            if self.grid_edit.as_ref().is_some_and(|e| e.stale) {
                return;
            }
            if self.grid_line.action == DrawAction::Properties
                && let Some(edit) = &self.grid_edit
            {
                self.grid_form.prepare_properties(
                    &edit.original,
                    &edit.id,
                    &self.source.store,
                    self.source.actor.as_deref(),
                )
            } else {
                self.grid_line.prepare(
                    self.grid_edit.as_ref().map(|e| e.id.as_str()),
                    &self.grid_form,
                    &self.source.store,
                    self.source.actor.as_deref(),
                )
            }
        } else if let Some(edit) = &self.grid_edit {
            if !edit.editable || edit.stale {
                return;
            }
            self.grid_form.prepare_update(
                &edit.original,
                &edit.id,
                &self.source.store,
                self.source.actor.as_deref(),
            )
        } else {
            self.grid_form
                .prepare(&self.source.store, self.source.actor.as_deref())
        };
        let request = match prepared {
            Ok(request) => request,
            Err(error) => {
                self.grid_note = Some(Err(error.to_string()));
                return;
            }
        };
        // A first grid in an empty model is framed at once, so it is seen where it was made.
        self.grid_fit_after = self.grid_edit.is_none()
            && self.loaded.as_ref().is_none_or(|loaded| {
                loaded
                    .snapshot
                    .elements()
                    .iter()
                    .all(|element| element.kind == beamcraft_engine::ElementKind::Grid)
            });
        self.spawn_grid_command(request);
    }

    /// Runs one grid command on a worker; [`App::poll_grid`] takes its outcome.
    fn spawn_grid_command(&mut self, request: EditGrid) {
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("beamcraft-create-grid".into())
            .spawn(move || {
                let _ = tx.send(
                    command::model_worker()
                        .and_then(|worker| crate::grid::commit(&worker, request)),
                );
            }) {
            Ok(_) => {
                self.grid_job = Some(rx);
                self.grid_note = None;
            }
            Err(_) => self.grid_note = Some(Err("The grid command could not be started.".into())),
        }
    }

    pub(super) fn poll_grid(&mut self) {
        let Some(rx) = &self.grid_job else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The grid edit ended without a result.",
            )),
        };
        self.grid_job = None;
        match result {
            Ok(_) => {
                self.set_grids_shown(true);
                self.pending_fit |= std::mem::take(&mut self.grid_fit_after);
                self.grid_refresh_edit = self.grid_edit.is_some();
                self.grid_note = Some(Ok(if self.grid_refresh_edit {
                    "Grid updated."
                } else {
                    "Grid created."
                }
                .into()));
                self.reload();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.reload();
                }
                self.grid_note = Some(Err(error.to_string()));
            }
        }
    }
}
