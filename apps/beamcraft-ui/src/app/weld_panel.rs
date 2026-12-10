// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Two selected parts define a fillet weld in the active model.

use super::App;
use crate::command;
use crate::edit::{Ray, pick_in};
use crate::tools::{MAX_TEXT, ToolError};
use beamcraft_commands::worker::{NewWeld, create_weld_at};
use beamcraft_host::control::Cancellation;
use beamcraft_model::id::ElementId;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use steel::model::command::{WeldLocation, WeldSide};

/// Where a weld is made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Location {
    #[default]
    Workshop,
    Site,
}

impl Location {
    /// The form label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Workshop => "Workshop",
            Self::Site => "Site",
        }
    }
}

/// Which side of the joint receives the weld.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Side {
    #[default]
    Arrow,
    Other,
    Both,
}

impl Side {
    /// The form label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Arrow => "Arrow",
            Self::Other => "Other",
            Self::Both => "Both",
        }
    }
}

/// The Weld bench's state between frames; everything else is on [`App`].
pub(crate) struct Panel {
    /// The part the first click picked, as the engine reported its id.
    pub(crate) main: Option<String>,
    /// The part the second click picked.
    pub(crate) secondary: Option<String>,
    /// The weld's required label.
    pub(crate) name: String,
    /// The fillet leg, as typed (`--size`, in millimetres).
    pub(crate) size: String,
    /// Workshop or site.
    pub(crate) location: Location,
    /// Arrow, other or both.
    pub(crate) side: Side,
    pub(super) commit_job: Option<Receiver<Result<(), ToolError>>>,
    /// The last outcome, shown under the form.
    pub(crate) note: Option<Result<String, String>>,
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self {
            main: None,
            secondary: None,
            name: "Weld".into(),
            size: String::new(),
            location: Location::default(),
            side: Side::default(),
            commit_job: None,
            note: None,
        }
    }

    fn busy(&self) -> bool {
        self.commit_job.is_some()
    }

    /// Forgets the picked pair; the form keeps its typed values.
    fn clear_placement(&mut self) {
        self.main = None;
        self.secondary = None;
    }
}

/// Parses the form size in millimetres.
fn size_mm(text: &str) -> Result<f64, String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 32 {
        return Err("Size: enter a number of millimetres".into());
    }
    text.parse::<f64>().map_or_else(
        |_| {
            Err(format!(
                "Size: \"{text}\" is not a number; use a period as the decimal separator"
            ))
        },
        |value| {
            if value.is_finite() {
                Ok(value)
            } else {
                Err(format!("Size: \"{text}\" is not a finite number"))
            }
        },
    )
}

impl Panel {
    fn prepare(&self, store: &Path, actor: Option<&str>) -> Result<NewWeld, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Name: enter a label for the weld".into());
        }
        if name.len() > MAX_TEXT {
            return Err(format!("Name: at most {MAX_TEXT} bytes"));
        }
        let (Some(main), Some(secondary)) = (self.main.as_deref(), self.secondary.as_deref())
        else {
            return Err("Pick the main part, then the secondary part, in the model view.".into());
        };
        let main = ElementId::parse(main.trim()).map_err(|error| error.to_string())?;
        let secondary = ElementId::parse(secondary.trim()).map_err(|error| error.to_string())?;
        if main == secondary {
            return Err(
                "A weld connects two distinct parts; pick a different secondary part.".into(),
            );
        }
        Ok(NewWeld {
            store: store.to_owned(),
            actor: actor.map(str::to_owned),
            name: name.to_owned(),
            main,
            secondary,
            size_mm: size_mm(&self.size)?,
            location: match self.location {
                Location::Workshop => WeldLocation::Workshop,
                Location::Site => WeldLocation::Site,
            },
            side: match self.side {
                Side::Arrow => WeldSide::Arrow,
                Side::Other => WeldSide::Other,
                Side::Both => WeldSide::Both,
            },
        })
    }
}

impl App {
    /// Resolves a placement click on the viewport: the first click picks the main part, the
    /// second the secondary part. The switches apply, as they do to selection, and with an
    /// active model view only what the view shows can be picked (V12), as selection does.
    pub(crate) fn weld_click(&mut self, ray: Ray) {
        if self.other_command_running() || self.weld.busy() {
            return;
        }
        let Some(loaded) = &self.loaded else {
            return;
        };
        let view = self.views.active_view().cloned();
        let picked = match view.as_ref() {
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
                let slot = if self.weld.main.is_none() {
                    &mut self.weld.main
                } else {
                    &mut self.weld.secondary
                };
                if slot.as_deref() == Some(id.as_str()) {
                    self.weld.note = Some(Err(
                        "Already picked; pick a different part for the other side.".into(),
                    ));
                    return;
                }
                *slot = Some(id);
                self.weld.note = None;
            }
            Ok(None) => {
                self.weld.note = Some(Err("No part was hit; aim at a model face.".into()));
            }
            Err(error) => self.weld.note = Some(Err(error.to_string())),
        }
    }

    /// Starts fillet weld creation in the model worker.
    pub(crate) fn start_weld_commit(&mut self) {
        if self.other_command_running() {
            self.weld.note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        let request = match self
            .weld
            .prepare(&self.source.store, self.source.actor.as_deref())
        {
            Ok(request) => request,
            Err(message) => {
                self.weld.note = Some(Err(message));
                return;
            }
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-weld-create".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    create_weld_at(&worker, request, &control)?;
                    Ok(())
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.weld.commit_job = Some(rx);
                self.weld.note = None;
            }
            Err(_) => self.weld.note = Some(Err("The weld command could not be started.".into())),
        }
    }

    /// Drains the weld commit; a success reloads the model the viewport shows.
    pub(crate) fn poll_weld(&mut self) {
        let Some(rx) = &self.weld.commit_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The weld edit ended without a result.",
            )),
        };
        self.weld.commit_job = None;
        match result {
            Ok(()) => {
                self.weld.clear_placement();
                self.weld.note = Some(Ok(
                    "Created weld. Pick the next pair, or press Esc to finish.".into(),
                ));
                self.reload();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.reload();
                }
                self.weld.note = Some(Err(error.to_string()));
            }
        }
    }

    /// The inspector panel of the Weld bench.
    /// The weld editor's action bar, pinned under the form by the inspector.
    pub(crate) fn weld_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.weld.busy() || self.other_command_running();
        let done = crate::kit::actions(ui, "Create weld", true, "Cancel", busy);
        if done.primary {
            self.start_weld_commit();
        }
        if done.cancel {
            self.weld.clear_placement();
            self.weld.note = None;
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    pub(crate) fn weld_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        let palette = crate::theme::Palette::current(ui);
        ui.set_max_width(ui.available_width());
        kit::type_box(ui, crate::theme::Icon::Weld, "Fillet weld");
        kit::section(ui, "weld", "Parts", true, |ui| {
            kit::prop_info(ui, "Main part", self.weld.main.as_deref(), "Click a part");
            kit::prop_info(
                ui,
                "Secondary part",
                self.weld.secondary.as_deref(),
                "Click a part",
            );
            kit::prop_row(ui, "", |ui| {
                ui.label(
                    egui::RichText::new(
                        match (self.weld.main.is_some(), self.weld.secondary.is_some()) {
                            (false, _) => "Click the main part in the model view.",
                            (true, false) => "Click the secondary part in the model view.",
                            (true, true) => "Both parts are picked.",
                        },
                    )
                    .size(11.0)
                    .color(palette.muted),
                );
            });
            kit::prop_row(ui, "", |ui| {
                if ui
                    .add_enabled(
                        self.weld.main.is_some() || self.weld.secondary.is_some(),
                        egui::Button::new("Clear picks"),
                    )
                    .clicked()
                {
                    self.weld.clear_placement();
                }
            });
        });
        kit::section(ui, "weld", "Weld", true, |ui| {
            kit::prop_text(ui, "Name", &mut self.weld.name);
            kit::prop_text(ui, "Size, mm", &mut self.weld.size);
            kit::prop_choice(
                ui,
                "weld-location",
                "Location",
                &mut self.weld.location,
                &[
                    (Location::Workshop, Location::Workshop.label()),
                    (Location::Site, Location::Site.label()),
                ],
            );
            kit::prop_choice(
                ui,
                "weld-side",
                "Side",
                &mut self.weld.side,
                &[
                    (Side::Arrow, Side::Arrow.label()),
                    (Side::Other, Side::Other.label()),
                    (Side::Both, Side::Both.label()),
                ],
            );
        });
        // Its outcome is told in the status bar (`App::status_note`).
    }
}
