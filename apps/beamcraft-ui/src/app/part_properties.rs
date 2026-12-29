// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The editable part fields shown for both individual parts and multi-selections.

use super::{
    App, choice_combo, class_field_with_hint, highest_first, level_choice_label, profile_row,
};
use crate::props::{Details, Form, MIXED_VALUE, MultiProperties, RevisionStamp};
use crate::tools::{Definitions, MAX_TEXT};
use beamcraft_host::control::Cancellation;
use std::sync::mpsc::{Receiver, TryRecvError};

pub(super) struct Read {
    ids: Vec<String>,
    /// The head this reading was asked for.
    head: Option<RevisionStamp>,
    cancel: Cancellation,
    pending: Option<Receiver<Result<MultiProperties, String>>>,
    pub(super) loaded: Option<Result<MultiProperties, String>>,
}

impl Drop for Read {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl App {
    pub(super) fn point_selection_details(&self) -> Option<&[Details]> {
        let head = self.props.head_stamp()?;
        let ids = self.selection_ids();
        if let [id] = ids.as_slice() {
            let details = self.props.details()?;
            return (details.id == *id && details.revision == *head)
                .then_some(std::slice::from_ref(details));
        }
        let read = self
            .part_properties
            .as_ref()
            .filter(|read| read.ids == ids)?;
        let properties = read.loaded.as_ref()?.as_ref().ok()?;
        (properties.revision == *head).then_some(properties.details.as_slice())
    }

    pub(super) fn poll_part_properties(&mut self) {
        if self.source.read_only() || self.bench != super::workbench::Bench::Select {
            return;
        }
        let ids = self.selection_ids();
        if ids.len() < 2 || !self.selection_has_part_properties(&ids) {
            self.part_properties = None;
            return;
        }
        if let Some(read) = &mut self.part_properties
            && read.ids == ids
        {
            if let Some(pending) = &read.pending {
                let result = match pending.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => {
                        Err("The property lookup ended without a result.".into())
                    }
                };
                // What was typed over the earlier reading and not applied yet stays.
                let result = result.map(|mut properties| {
                    if let Some(Ok(earlier)) = &read.loaded {
                        earlier.carry_edits(&mut properties);
                    }
                    properties
                });
                read.loaded = Some(result);
                read.pending = None;
            }
            // The model moved: the parts are read again, once for each head.
            let head = self.props.head_stamp();
            let current = matches!(&read.loaded, Some(Ok(p)) if Some(&p.revision) == head);
            if head.is_none() || current || read.head.as_ref() == head || ids.len() > 100 {
                return;
            }
        }
        // The earlier reading stays on screen until the new one arrives.
        let earlier = self
            .part_properties
            .as_mut()
            .filter(|read| read.ids == ids)
            .and_then(|read| read.loaded.take())
            .filter(Result::is_ok);
        let cancel = Cancellation::default();
        let mut read = Read {
            ids: ids.clone(),
            head: self.props.head_stamp().cloned(),
            cancel: cancel.clone(),
            pending: None,
            loaded: earlier,
        };
        if ids.len() > 100 {
            read.loaded = Some(Err("Select up to 100 parts to edit together.".into()));
        } else {
            let (tx, rx) = std::sync::mpsc::channel();
            let store = self.source.store.clone();
            let worker = std::thread::Builder::new()
                .name("beamcraft-properties-read".into())
                .spawn(move || {
                    let result = crate::command::model_worker()
                        .map_err(|e| e.to_string())
                        .and_then(|worker| {
                            ids.iter()
                                .map(|id| {
                                    crate::command::lookup(&worker, &store, id, &cancel)
                                        .map_err(|e| e.to_string())
                                })
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .and_then(MultiProperties::new);
                    let _ = tx.send(result);
                });
            if worker.is_ok() {
                read.pending = Some(rx);
            } else {
                read.loaded = Some(Err("The property lookup could not be started.".into()));
            }
        }
        self.part_properties = Some(read);
    }

    pub(super) fn selection_has_part_properties(&self, ids: &[String]) -> bool {
        use beamcraft_engine::{ElementId, ElementKind};
        self.loaded.as_ref().is_some_and(|loaded| {
            ids.iter().all(|id| {
                ElementId::parse(id)
                    .ok()
                    .and_then(|id| loaded.snapshot.element(&id))
                    .is_some_and(|part| {
                        matches!(
                            part.kind,
                            ElementKind::Plate | ElementKind::Beam | ElementKind::Column
                        )
                    })
            })
        })
    }

    pub(super) fn multiple_part_properties(&mut self, ui: &mut egui::Ui, ids: &[String]) {
        let busy = self.other_command_running() || self.select_job.is_some();
        if !self.selection_has_part_properties(ids) {
            ui.label(format!("{} elements selected. There are no shared editable part properties for this selection.", ids.len()));
            return;
        }
        let Some(read) = self.part_properties.as_mut().filter(|r| r.ids == ids) else {
            return;
        };
        // The status bar tells that they are being read.
        let Some(result) = &mut read.loaded else {
            return;
        };
        match result {
            Ok(properties) => {
                let current = self.props.head_stamp() == Some(&properties.revision);
                let reading =
                    read.pending.is_some() || self.props.head_stamp() != read.head.as_ref();
                let first = properties.details.first();
                let same_kind = first.filter(|first| {
                    properties
                        .details
                        .iter()
                        .all(|part| part.kind == first.kind)
                });
                let label = match same_kind.map(|part| part.kind.as_str()) {
                    Some("plate") => "plates",
                    Some("column") => "columns",
                    Some("beam") => "beams",
                    _ => "parts",
                };
                crate::kit::type_box(
                    ui,
                    crate::theme::Icon::Block,
                    &format!("{} {label} selected", ids.len()),
                );
                let fields = Fields {
                    plate: properties.details.iter().all(Details::is_plate),
                    profile: properties.details.iter().all(|part| part.profile.is_some()),
                    position: properties
                        .details
                        .iter()
                        .all(|part| part.member_axis().is_some()),
                    mixed: true,
                };
                let levels = first.map_or(&[][..], |part| part.levels.as_slice());
                let opened = ui
                    .add_enabled_ui(current && !busy, |ui| {
                        draw(
                            ui,
                            &mut properties.form,
                            &properties.baseline,
                            fields,
                            &self.tools.definitions,
                            levels,
                        )
                    })
                    .inner;
                if current {
                    if opened {
                        self.open_profile_catalog(
                            super::profile_catalog::ProfileTarget::PartSelection,
                        );
                    }
                    return;
                }
                if reading {
                    return;
                }
                ui.label("The model changed. Reload properties before applying edits.");
            }
            Err(reason) => {
                ui.label(reason.as_str());
            }
        }
        if ui
            .add_enabled(!busy, egui::Button::new("Reload properties"))
            .clicked()
        {
            self.part_properties = None;
            self.reread();
        }
    }
}

pub(super) struct Fields {
    pub(super) plate: bool,
    pub(super) profile: bool,
    pub(super) position: bool,
    pub(super) mixed: bool,
}

fn text(ui: &mut egui::Ui, label: &str, value: &mut String, before: &str, mixed: bool) {
    crate::kit::mark_next_changed(ui, value != before);
    crate::kit::prop_text_edit(
        ui,
        label,
        egui::TextEdit::singleline(value)
            .hint_text(if mixed && before.is_empty() {
                "Mixed"
            } else {
                ""
            })
            .char_limit(MAX_TEXT),
    );
}

fn list(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    before: &str,
    choices: &[(&str, &str)],
) {
    crate::kit::mark_next_changed(ui, value != before);
    crate::kit::prop_row(ui, label, |ui| {
        let shown = choices
            .iter()
            .find(|(token, _)| *token == *value)
            .map_or("Mixed", |(_, name)| *name);
        egui::ComboBox::from_id_salt(label)
            .width(ui.available_width())
            .truncate()
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for (token, name) in choices {
                    ui.selectable_value(value, (*token).to_owned(), *name);
                }
            });
    });
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    form: &mut Form,
    before: &Form,
    fields: Fields,
    definitions: &Definitions,
    levels: &[(String, String, f64)],
) -> bool {
    let mark = crate::kit::mark_next_changed;
    let mixed = fields.mixed;
    crate::kit::section(ui, "part", "Identity", true, |ui| {
        text(ui, "Name", &mut form.name, &before.name, mixed);
        mark(ui, form.class != before.class);
        class_field_with_hint(
            ui,
            &mut form.class,
            if mixed && before.class.is_empty() {
                "Mixed"
            } else {
                ""
            },
        );
    });
    let mut open_profile = false;
    crate::kit::section(ui, "part", "Section and material", true, |ui| {
        if fields.profile {
            mark(ui, form.profile != before.profile);
            open_profile = profile_row(
                ui,
                "props-profile",
                &mut form.profile,
                &definitions.profiles,
                mixed,
            );
        }
        mark(ui, form.material != before.material);
        choice_combo(
            ui,
            "props-material",
            "Material",
            &mut form.material,
            &definitions.materials,
            false,
        );
        if fields.plate {
            text(
                ui,
                "Thickness, mm",
                &mut form.thickness,
                &before.thickness,
                mixed,
            );
            list(
                ui,
                "Thickness from",
                &mut form.thickness_side,
                &before.thickness_side,
                super::creation_panel::THICKNESS_SIDES,
            );
        }
    });
    if fields.position {
        crate::kit::section(ui, "part", "Position", true, |ui| {
            list(
                ui,
                "On plane",
                &mut form.plane,
                &before.plane,
                &[("left", "Left"), ("centre", "Middle"), ("right", "Right")],
            );
            text(
                ui,
                "On plane offset, mm",
                &mut form.plane_offset,
                &before.plane_offset,
                mixed,
            );
            text(
                ui,
                "Rotation, °",
                &mut form.roll_deg,
                &before.roll_deg,
                mixed,
            );
            list(
                ui,
                "At depth",
                &mut form.depth,
                &before.depth,
                &[("front", "Front"), ("centre", "Middle"), ("back", "Behind")],
            );
            text(
                ui,
                "At depth offset, mm",
                &mut form.depth_offset,
                &before.depth_offset,
                mixed,
            );
            text(
                ui,
                "Start offset, mm",
                &mut form.start_offset,
                &before.start_offset,
                mixed,
            );
            text(
                ui,
                "End offset, mm",
                &mut form.end_offset,
                &before.end_offset,
                mixed,
            );
        });
    }
    crate::kit::section(ui, "part", "Placement", true, |ui| {
        mark(ui, form.level != before.level);
        crate::kit::prop_row(ui, "Level", |ui| {
            let shown = match form.level.as_deref() {
                None => super::LEVEL_NONE.into(),
                Some(MIXED_VALUE) => "Mixed".into(),
                Some(id) => level_choice_label(id, levels),
            };
            egui::ComboBox::from_id_salt("props-level")
                .width(ui.available_width())
                .truncate()
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut form.level, None, super::LEVEL_NONE);
                    for (id, _, _) in highest_first(levels) {
                        ui.selectable_value(
                            &mut form.level,
                            Some(id.clone()),
                            level_choice_label(id, levels),
                        );
                    }
                });
        });
        for ((axis, value), before) in ["X, mm", "Y, mm", "Z, mm"]
            .into_iter()
            .zip(&mut form.translation)
            .zip(&before.translation)
        {
            text(ui, axis, value, before, mixed);
        }
    });
    open_profile
}
