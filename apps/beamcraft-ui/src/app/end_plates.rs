// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Inspect saved end plate owners without entering the bolt editing bench.

use super::App;
use crate::{command, edit::mm_text, tools::ToolError};
use beamcraft_commands::worker::{self, EndPlateQuery, EndPlateView};
use beamcraft_host::control::Cancellation;
use beamcraft_model::{digest::ContentDigest, id::ElementId};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

type Reading = Result<Vec<EndPlateView>, ToolError>;

enum State {
    Loading(Receiver<Reading>),
    Ready(Reading),
}

pub(super) struct Catalog {
    manifest: ContentDigest,
    cancel: Cancellation,
    state: State,
    listing: bool,
    focus: bool,
}

impl Drop for Catalog {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Catalog {
    fn poll(&mut self, current: Option<ContentDigest>) {
        if current != Some(self.manifest) {
            self.cancel.cancel();
            self.state = State::Ready(Err(ToolError::local(
                "BASE_REVISION_MISMATCH",
                "Model changed. Close the catalog and reopen after reload.",
            )));
        } else if let State::Loading(rx) = &self.state {
            self.state = match rx.try_recv() {
                Ok(result) => State::Ready(result),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => State::Ready(Err(ToolError::local(
                    "BACKEND_UNAVAILABLE",
                    "The component worker stopped.",
                ))),
            };
        }
    }
}

impl App {
    pub(super) fn can_inspect_components(&self) -> bool {
        !self.source.read_only()
            && self.loaded.is_some()
            && self.reload_job.is_none()
            && !self.reload_queued
            && self.refresh_error.is_none()
            && self.select_job.is_none()
            && self.pending_selection_clicks.is_empty()
            && !self.other_command_running()
    }

    pub(super) fn open_components(&mut self) {
        if !self.can_inspect_components() {
            return;
        }
        let selection = self.selection_ids();
        let query = if selection.is_empty() {
            EndPlateQuery::Catalog
        } else {
            let ids = selection
                .iter()
                .map(|id| ElementId::parse(id))
                .collect::<Result<Vec<_>, _>>();
            match ids {
                Ok(ids) => EndPlateQuery::Selection(ids),
                Err(_) => {
                    self.tool_note = Some(Err("INVALID_ARGUMENT: select model elements.".into()));
                    return;
                }
            }
        };
        self.close_menu();
        self.read_components(query);
    }

    fn read_components(&mut self, query: EndPlateQuery) {
        let Some(loaded) = &self.loaded else { return };
        let manifest = loaded.snapshot.pin().revision();
        let listing = matches!(query, EndPlateQuery::Catalog);
        let store = self.source.store.clone();
        let cancel = Cancellation::default();
        let flag = cancel.clone();
        let (tx, rx) = channel();
        let job = std::thread::Builder::new()
            .name("beamcraft-end-plates".into())
            .spawn(move || {
                let result: Reading = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(flag)?;
                    Ok(worker::end_plates_at(
                        &worker, store, manifest, query, &control,
                    )?)
                })();
                let _ = tx.send(result);
            });
        let state = match job {
            Ok(_) => State::Loading(rx),
            Err(_) => State::Ready(Err(ToolError::local(
                "BACKEND_UNAVAILABLE",
                "Cannot start the component reader.",
            ))),
        };
        self.components = Some(Catalog {
            manifest,
            cancel,
            state,
            listing,
            focus: true,
        });
    }

    pub(super) fn component_dialog(&mut self, ctx: &egui::Context) {
        let current = self
            .loaded
            .as_ref()
            .filter(|_| {
                self.reload_job.is_none() && !self.reload_queued && self.refresh_error.is_none()
            })
            .map(|l| l.snapshot.pin().revision());
        let Some(catalog) = &mut self.components else {
            return;
        };
        catalog.poll(current);
        let mut next = None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("end-plate-catalog")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(260., 510.));
            ui.heading("Component catalog");
            ui.label("End plates  ·  Saved properties  ·  Read only");
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.55)
                .show(ui, |ui| match &catalog.state {
                    State::Loading(_) => {
                        ui.spinner();
                    }
                    State::Ready(Err(error)) => {
                        ui.label(format!("{} · {}", error.code, error.message));
                    }
                    State::Ready(Ok(rows)) if catalog.listing => {
                        if rows.is_empty() {
                            ui.label("No end plates in this revision.");
                        }
                        for row in rows {
                            let button = ui.button(format!("{}   {}", row.name, row.owner));
                            if catalog.focus {
                                button.request_focus();
                                catalog.focus = false;
                            }
                            if button.clicked() {
                                next = Some(EndPlateQuery::Owner(row.owner));
                            }
                        }
                    }
                    State::Ready(Ok(rows)) => {
                        if let [row] = rows.as_slice() {
                            properties(ui, row);
                        } else {
                            ui.label("DEPENDENCY_CONFLICT · Expected one end plate.");
                        }
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                if !catalog.listing
                    && current == Some(catalog.manifest)
                    && ui.button("All end plates").clicked()
                {
                    next = Some(EndPlateQuery::Catalog);
                }
                close = ui.button("Close").clicked();
            });
        });
        if close || modal.should_close() {
            self.components = None;
        } else if let Some(query) = next {
            self.read_components(query);
        }
    }
}

fn properties(ui: &mut egui::Ui, row: &EndPlateView) {
    ui.strong(&row.name);
    egui::Grid::new("end-plate-roles").show(ui, |ui| {
        for (key, id) in [
            ("Owner", row.owner),
            ("Column", row.column),
            ("Beam", row.beam),
            ("Plate", row.plate),
            ("Weld", row.weld),
            ("Bolt group", row.group),
        ] {
            ui.label(key);
            ui.monospace(id.to_string());
            ui.end_row();
        }
    });
    ui.separator();
    ui.label(format!("Gauge   {} mm", mm_text(row.gauge_mm)));
    let intervals = row
        .spacings_mm
        .iter()
        .copied()
        .map(mm_text)
        .collect::<Vec<_>>()
        .join(", ");
    ui.label(format!("Longitudinal intervals (mm)   {intervals}"));
}
