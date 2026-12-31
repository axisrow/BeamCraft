// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Inspect saved end plate owners without entering the bolt editing bench, and edit the two
//! values the supported owner edit takes. The engine solves them on the displayed revision
//! before drilling. A separate single-rib edit changes only its contour and following weld.

use super::App;
use super::bolt_panel::{distances, format_distances, number};
use crate::{command, edit::mm_text, tools::ToolError};
use beamcraft_commands::rib::EditRib;
use beamcraft_commands::worker::{
    self, ChangedElement, EndPlateEdit, EndPlatePreview, EndPlateQuery, EndPlateValues,
    EndPlateView, RibEdit, RibSize,
};
use beamcraft_engine::ViewSnapshot;
use beamcraft_host::control::Cancellation;
use beamcraft_model::{digest::ContentDigest, id::ElementId};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use steel::engine::bolt::Bounds;

type Reading = Result<Vec<EndPlateView>, ToolError>;
type Solving = Result<EndPlatePreview, ToolError>;
type Committing = Result<ChangedElement, ToolError>;

enum State {
    Loading(Receiver<Reading>),
    Ready(Reading),
}

/// What the engine said about the values the form shows.
enum Answer {
    /// The values were not solved, or were typed since the last answer.
    Unsolved,
    /// The isolated worker is deciding them on the displayed revision.
    Solving(Cancellation, Receiver<Solving>),
    /// What the supported edit would drill. Nothing is written.
    Solved(Box<EndPlatePreview>),
    /// The engine's refusal, or the form's own. The values stay editable.
    Refused(ToolError),
}

enum Write {
    Drilling(EndPlateValues),
    Rib(ContentDigest, EditRib),
}

struct RibDraft {
    length: String,
    depth: String,
}

impl RibDraft {
    fn stored(rib: &RibSize) -> Self {
        Self {
            length: rib.length_mm.to_string(),
            depth: rib.depth_mm.to_string(),
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, rib: &RibSize) -> Option<EditRib> {
        ui.heading(format!("Owned rib · {}", rib.shape));
        ui.label(format!("{} · This side only", rib.id));
        ui.label("Length, mm");
        ui.text_edit_singleline(&mut self.length);
        ui.label("Depth, mm");
        ui.text_edit_singleline(&mut self.depth);
        let edit = match self.edit(rib) {
            Ok(edit) => edit,
            Err(message) => {
                ui.colored_label(crate::theme::Palette::current(ui).error, message);
                None
            }
        };
        if ui.add_enabled(edit.is_some(), egui::Button::new("Apply rib")).clicked() {
            edit
        } else {
            None
        }
    }

    fn edit(&self, rib: &RibSize) -> Result<Option<EditRib>, String> {
        let length = number("Length", &self.length)?;
        let depth = number("Depth", &self.depth)?;
        let edit = EditRib {
            target_id: rib.id,
            length_mm: (length != rib.length_mm).then_some(length),
            depth_mm: (depth != rib.depth_mm).then_some(depth),
            shape: None,
        };
        if edit.length_mm.is_none() && edit.depth_mm.is_none() {
            return Ok(None);
        }
        edit.validate_arguments()
            .map_err(|_| "Enter positive rib dimensions within the plate size limit.".to_owned())?;
        Ok(Some(edit))
    }
}

/// The two typed values of the owner on display.
struct Form {
    rib: Option<RibDraft>,
    intervals: String,
    gauge: String,
    /// The stored layout the fields were filled with, at the record's full precision.
    stored: EndPlateValues,
    answer: Answer,
    /// The intervals field takes the keyboard focus once its row appears.
    focus: bool,
    /// Apply takes the focus once the engine answered values that differ from the stored ones.
    focus_apply: bool,
}

impl Form {
    /// The form filled with the stored layout of `row`.
    fn stored(row: &EndPlateView) -> Self {
        Self {
            rib: None,
            intervals: format_distances(&row.spacings_mm),
            gauge: mm_text(row.gauge_mm),
            stored: EndPlateValues {
                spacings_mm: row.spacings_mm.clone(),
                gauge_mm: row.gauge_mm,
            },
            answer: Answer::Unsolved,
            focus: true,
            focus_apply: false,
        }
    }

    /// The values as typed: detailer notation for the intervals, one number for the gauge.
    /// A field that still shows the stored text keeps the stored number: the text stops at
    /// three decimals, the record does not.
    fn values(&self) -> Result<EndPlateValues, String> {
        let stored = &self.stored;
        Ok(EndPlateValues {
            spacings_mm: if self.intervals == format_distances(&stored.spacings_mm) {
                stored.spacings_mm.clone()
            } else {
                distances("Intervals", &self.intervals)?
            },
            gauge_mm: if self.gauge == mm_text(stored.gauge_mm) {
                stored.gauge_mm
            } else {
                number("Gauge", &self.gauge)?
            },
        })
    }

    /// Whether the values on display differ from the stored layout. Only a change is applied:
    /// an unchanged edit would write a revision that alters nothing but the hole identities.
    fn changed(&self) -> bool {
        self.values().is_ok_and(|values| values != self.stored)
    }

    /// A field changed: whatever the engine said no longer describes the form.
    fn edited(&mut self) {
        if let Answer::Solving(cancel, _) = &self.answer {
            cancel.cancel();
        }
        self.answer = Answer::Unsolved;
    }

    /// The solved drilling of exactly the values on display, when the engine answered for them.
    fn solved(&self) -> Option<&EndPlatePreview> {
        match &self.answer {
            Answer::Solved(preview) => Some(preview),
            _ => None,
        }
    }

    /// Takes the worker's answer to the pending solve; true when the form is newly solved.
    fn poll_answer(&mut self) -> bool {
        let Answer::Solving(_, rx) = &self.answer else {
            return false;
        };
        let outcome = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "BACKEND_UNAVAILABLE",
                "The component worker stopped.",
            )),
        };
        self.answer = match outcome {
            Ok(preview) => Answer::Solved(Box::new(preview)),
            Err(error) => Answer::Refused(error),
        };
        if self.solved().is_some() {
            // A solve of the stored values has nothing to apply, so Apply stays out of the
            // keyboard's way.
            self.focus_apply = self.changed();
            return true;
        }
        false
    }
}

/// What the catalog's polling asks of the window.
enum Polled {
    /// Nothing to do.
    None,
    /// The catalog's own edit is acknowledged: show the revision it made.
    Written(ChangedElement),
    /// The edit's result was lost: reload to learn what the model holds.
    Unknown,
}

/// The revision the catalog's own edit was acknowledged in.
struct Acknowledged {
    /// Manifest digest of that revision, when the reply named a well-formed one.
    manifest: Option<ContentDigest>,
    /// Sequence of that revision, for the note.
    sequence: u64,
    /// The record already held the values, so nothing was written.
    replayed: bool,
}

/// Which revision the window shows once the reload after the catalog's own edit has landed.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    /// The reload is still running.
    Waiting,
    /// The revision the edit was acknowledged in.
    Exact,
    /// Another revision: the model moved on, or was undone, meanwhile.
    Other,
    /// The reply named no well-formed digest, so the two cannot be told apart.
    Unverified,
}

impl Acknowledged {
    /// The outcome note. Whatever the reload brought, it never passes the values on screen
    /// off as the ones this edit stored.
    fn note(&self, shown: Shown) -> String {
        let applied = || {
            if self.replayed {
                "Nothing was written: the record already held these values.".to_owned()
            } else {
                format!("Applied: revision {}.", self.sequence)
            }
        };
        match shown {
            Shown::Waiting => applied(),
            Shown::Exact => format!(
                "{} The values below are read back from the stored record of that revision.",
                applied()
            ),
            Shown::Other => format!(
                "{} The model now shows a different revision: the values below are read from \
                 it and may differ from those of that edit.",
                applied()
            ),
            Shown::Unverified => format!(
                "{} The values below are read back from the revision now on screen.",
                applied()
            ),
        }
    }

    /// How `shown`, the revision on screen, relates to the acknowledged one.
    fn shown(&self, shown: Option<ContentDigest>) -> Shown {
        match (shown, self.manifest) {
            (Some(shown), Some(acknowledged)) if shown == acknowledged => Shown::Exact,
            (Some(_), Some(_)) => Shown::Other,
            (Some(_), None) => Shown::Unverified,
            (None, _) => Shown::Unverified,
        }
    }
}

pub(super) struct Catalog {
    manifest: ContentDigest,
    cancel: Cancellation,
    state: State,
    listing: bool,
    focus: bool,
    /// The edit form of the single owner on display.
    form: Option<Form>,
    /// The owner's write to the model worker, while it runs.
    commit: Option<Receiver<Committing>>,
    /// The catalog's own edit is acknowledged: the window is reloading to show it.
    reread: bool,
    /// The revision that edit was acknowledged in.
    acknowledged: Option<Acknowledged>,
    /// The outcome of the catalog's own edit.
    note: Option<Result<String, String>>,
}

impl Drop for Catalog {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(form) = &mut self.form {
            form.edited();
        }
    }
}

impl Catalog {
    /// The single owner on display.
    fn owner(&self) -> Option<ElementId> {
        let State::Ready(Ok(rows)) = &self.state else {
            return None;
        };
        let [row] = rows.as_slice() else {
            return None;
        };
        Some(row.owner)
    }

    /// The catalog's own edit is acknowledged and the window finished reloading. The owner is
    /// read again from `shown`, the revision now on screen, and the note says whether that is
    /// the revision the edit was acknowledged in. With no revision on screen, a failed reload,
    /// nothing is read: the typed mismatch reports it.
    fn settled(&mut self, shown: Option<ContentDigest>) -> Option<EndPlateQuery> {
        self.reread = false;
        // A failed reload put no revision on screen: nothing is read, and the note claims only
        // what happened.
        let owner = self.owner()?;
        let shown = shown?;
        let acknowledged = self.acknowledged.as_ref()?;
        self.note = Some(Ok(acknowledged.note(acknowledged.shown(Some(shown)))));
        Some(EndPlateQuery::Owner(owner))
    }

    /// `current` is the revision on screen, which stays the displayed one while the window
    /// reloads, and `None` when the last reload failed.
    fn poll(&mut self, current: Option<ContentDigest>) -> Polled {
        // The store watcher reloads the window for the catalog's own commit too, before its
        // acknowledgement is polled and after the owner was read again. What that reload
        // brings decides once it is on screen; and while the catalog's own write runs a moving
        // head is what it expects, so the model changed only once that write answered and the
        // revision on screen is known and is another one.
        if !self.reread && self.commit.is_none() && current != Some(self.manifest) {
            self.cancel.cancel();
            if let Some(form) = &mut self.form {
                form.edited();
            }
            self.state = State::Ready(Err(ToolError::local(
                "BASE_REVISION_MISMATCH",
                "Model changed. Close the catalog and reopen after reload.",
            )));
        } else if let State::Loading(rx) = &self.state {
            self.state = match rx.try_recv() {
                Ok(result) => State::Ready(result),
                Err(TryRecvError::Empty) => return Polled::None,
                Err(TryRecvError::Disconnected) => State::Ready(Err(ToolError::local(
                    "BACKEND_UNAVAILABLE",
                    "The component worker stopped.",
                ))),
            };
        }
        // The single owner's form appears with its properties.
        if !self.listing
            && self.form.is_none()
            && let State::Ready(Ok(rows)) = &self.state
            && let [row] = rows.as_slice()
        {
            self.form = Some(Form::stored(row));
        }
        let solved = self.form.as_mut().is_some_and(Form::poll_answer);
        if solved {
            self.note = None;
        }
        let Some(rx) = &self.commit else {
            return Polled::None;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return Polled::None,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The end plate command ended without a result.",
            )),
        };
        self.commit = None;
        match result {
            Ok(change) => {
                let acknowledged = Acknowledged {
                    manifest: change.revision.manifest.parse().ok(),
                    sequence: change.revision.sequence,
                    replayed: change.replayed,
                };
                self.note = Some(Ok(acknowledged.note(Shown::Waiting)));
                self.reread = true;
                self.acknowledged = Some(acknowledged);
                Polled::Written(change)
            }
            Err(error) => {
                self.note = Some(Err(format!("{} · {}", error.code, error.message)));
                if error.code == "OUTCOME_UNKNOWN" {
                    Polled::Unknown
                } else {
                    Polled::None
                }
            }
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
        self.read_components(query, None);
    }

    fn read_components(&mut self, query: EndPlateQuery, note: Option<Result<String, String>>) {
        // A catalog whose own write is running is the only listener for its acknowledgement.
        if self
            .components
            .as_ref()
            .is_some_and(|catalog| catalog.commit.is_some())
        {
            return;
        }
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
            form: None,
            commit: None,
            reread: false,
            acknowledged: None,
            note,
        });
    }

    /// Shows the outcome of the catalog's own action in its dialog.
    fn component_note(&mut self, note: Result<String, String>) {
        if let Some(catalog) = self.components.as_mut() {
            catalog.note = Some(note);
        }
    }

    /// Asks the isolated worker what the typed values drill on the displayed revision.
    fn solve_end_plate(&mut self, owner: ElementId, values: EndPlateValues) {
        let Some(catalog) = self.components.as_mut() else {
            return;
        };
        let manifest = catalog.manifest;
        let store = self.source.store.clone();
        let cancel = Cancellation::default();
        let flag = cancel.clone();
        let (tx, rx) = channel();
        let job = std::thread::Builder::new()
            .name("beamcraft-end-plate-solve".into())
            .spawn(move || {
                let result: Solving = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(flag)?;
                    Ok(worker::end_plate_preview_at(
                        &worker, store, manifest, owner, values, &control,
                    )?)
                })();
                let _ = tx.send(result);
            });
        let Some(form) = catalog.form.as_mut() else {
            return;
        };
        form.answer = match job {
            Ok(_) => Answer::Solving(cancel, rx),
            Err(_) => Answer::Refused(ToolError::local(
                "BACKEND_UNAVAILABLE",
                "Cannot start the component reader.",
            )),
        };
    }

    /// Starts the owner's write: one revision through the supported owner edit.
    fn commit_end_plate(&mut self, owner: ElementId, write: Write) {
        if self.other_command_running() {
            self.component_note(Err(
                "Another command is running; wait for it to finish.".into()
            ));
            return;
        }
        let store = self.source.store.clone();
        let actor = self.source.actor.clone();
        let (tx, rx) = channel();
        let job = std::thread::Builder::new()
            .name("beamcraft-end-plate-write".into())
            .spawn(move || {
                let result: Committing = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    match write {
                        Write::Drilling(values) => {
                            let request = EndPlateEdit {
                                store,
                                actor,
                                owner,
                                values,
                            };
                            Ok(worker::edit_end_plate_at(&worker, request, &control)?)
                        }
                        Write::Rib(manifest, edit) => {
                            let request = RibEdit {
                                store,
                                actor,
                                owner,
                                manifest,
                                rib: edit.target_id,
                                length_mm: edit.length_mm,
                                depth_mm: edit.depth_mm,
                            };
                            Ok(worker::edit_rib_at(&worker, request, &control)?)
                        }
                    }
                })();
                let _ = tx.send(result);
            });
        match job {
            Ok(_) => {
                if let Some(catalog) = self.components.as_mut() {
                    catalog.note = None;
                    catalog.commit = Some(rx);
                }
            }
            Err(_) => self.component_note(Err(
                "BACKEND_UNAVAILABLE · The end plate command could not be started.".into(),
            )),
        }
    }

    pub(super) fn component_dialog(&mut self, ctx: &egui::Context) {
        // The revision on screen, unless the last reload failed. While a reload runs or waits
        // the catalog holds for what it brings instead of counting the model as changed.
        let unreadable = self.refresh_error.is_some();
        let current = self
            .loaded
            .as_ref()
            .filter(|_| !unreadable)
            .map(|l| l.snapshot.pin().revision());
        let reloading = self.reload_job.is_some() || self.reload_queued;
        // After the catalog's own edit the owner is read again, from the revision the reload
        // brought on screen, and the note says whether that is the revision the edit was
        // acknowledged in. After a failed reload nothing is read: the typed mismatch below
        // says so instead.
        if self
            .components
            .as_ref()
            .is_some_and(|catalog| catalog.reread)
            && !reloading
        {
            let reread = self
                .components
                .as_mut()
                .and_then(|catalog| catalog.settled(current));
            if let Some(query) = reread {
                let note = self
                    .components
                    .as_mut()
                    .and_then(|catalog| catalog.note.take());
                self.read_components(query, note);
            }
        }
        let polled = self
            .components
            .as_mut()
            .map_or(Polled::None, |catalog| catalog.poll(current));
        match polled {
            Polled::None => {}
            Polled::Written(change) => {
                self.props.observe_head(Some(change.revision.into()));
                self.keep_camera = true;
                self.reload();
            }
            // Never claim a rollback or retry: reload, and let the stored record say what holds.
            Polled::Unknown => self.reload(),
        }
        // The snapshot is the one on screen until a reload replaces it.
        let snapshot = self
            .loaded
            .as_ref()
            .filter(|_| !unreadable)
            .map(|l| l.snapshot.as_ref());
        // An acknowledgement just polled starts the reload that shows it.
        let reloading = self.reload_job.is_some() || self.reload_queued;
        let Some(catalog) = self.components.as_mut() else {
            return;
        };
        let mut close = false;
        let mut next = None;
        let mut solve = None;
        let mut apply = None;
        let Catalog {
            manifest,
            state,
            listing,
            focus,
            form,
            commit,
            reread,
            note,
            ..
        } = catalog;
        let busy = commit.is_some() || *reread;
        let current = current == Some(*manifest) && !reloading;
        let modal = egui::Modal::new(egui::Id::unique("end-plate-catalog")).show(ctx, |ui| {
            let palette = crate::theme::Palette::current(ui);
            ui.set_width((ctx.content_rect().width() - 64.).clamp(260., 510.));
            ui.heading("Component catalog");
            ui.label(if *listing {
                "End plates  ·  Saved properties  ·  Read only"
            } else if form.as_ref().is_some_and(|form| form.rib.is_some()) {
                "Owned rib  ·  The plate contour and its contact weld change together"
            } else {
                "End plates  ·  Station intervals and gauge  ·  Solved before it is written"
            });
            // The catalog's own work is named where it stays visible, whatever the form's height.
            if commit.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Writing one revision…");
                });
            } else if *reread {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the revision that was written…");
                });
            } else if reloading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the model again…");
                });
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.8)
                .show(ui, |ui| {
                    if let Some(outcome) = note {
                        match outcome {
                            Ok(text) => {
                                ui.colored_label(palette.muted, text);
                            }
                            Err(text) => {
                                ui.colored_label(palette.error, text);
                            }
                        }
                    }
                    match state {
                        State::Loading(_) => {
                            ui.spinner();
                        }
                        State::Ready(Err(error)) => {
                            ui.colored_label(
                                palette.error,
                                format!("{} · {}", error.code, error.message),
                            );
                        }
                        State::Ready(Ok(rows)) if *listing => {
                            if rows.is_empty() {
                                ui.label("No end plates in this revision.");
                            }
                            for row in rows.iter() {
                                let button = ui.button(format!("{}   {}", row.name, row.owner));
                                if *focus {
                                    button.request_focus();
                                    *focus = false;
                                }
                                if button.clicked() {
                                    next = Some(EndPlateQuery::Owner(row.owner));
                                }
                            }
                        }
                        State::Ready(Ok(rows)) => {
                            if let [row] = rows.as_slice() {
                                properties(ui, row);
                                if let Some(form) = form {
                                    if let (Some(rib), Some(draft)) = (&row.rib, &mut form.rib) {
                                        ui.add_enabled_ui(current && !busy, |ui| {
                                            if let Some(edit) = draft.show(ui, rib) {
                                                apply = Some(Write::Rib(*manifest, edit));
                                            }
                                        });
                                    } else {
                                        if let Some(rib) = &row.rib {
                                            let clean =
                                                form.values().is_ok_and(|v| v == form.stored);
                                            let button = egui::Button::new("Edit owned rib");
                                            let enabled = current && !busy && clean;
                                            if ui.add_enabled(enabled, button).clicked() {
                                                form.edited();
                                                form.rib = Some(RibDraft::stored(rib));
                                            }
                                        }
                                        if form.rib.is_none() {
                                            edit_form(
                                                ui, form, row.plate, snapshot, busy, current,
                                                &mut solve,
                                            );
                                        }
                                    }
                                }
                            } else {
                                ui.colored_label(
                                    palette.error,
                                    "DEPENDENCY_CONFLICT · Expected one end plate.",
                                );
                            }
                        }
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                // Like Cancel, this waits for the catalog's own write: replacing the catalog
                // would drop the acknowledgement nobody else polls.
                if !*listing
                    && ui
                        .add_enabled(current && !busy, egui::Button::new("All end plates"))
                        .clicked()
                {
                    next = Some(EndPlateQuery::Catalog);
                }
                close = ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(if *listing { "Close" } else { "Cancel" }),
                    )
                    .clicked();
                if let Some(form) = form.as_mut().filter(|form| form.rib.is_none()) {
                    // Only values that differ from the stored layout are applied.
                    let ready = current && !busy && form.solved().is_some() && form.changed();
                    let button = ui.add_enabled(ready, egui::Button::new("Apply"));
                    if std::mem::take(&mut form.focus_apply) {
                        button.request_focus();
                    }
                    if button.clicked()
                        && let Ok(values) = form.values()
                    {
                        apply = Some(Write::Drilling(values));
                    }
                }
            });
        });
        // The catalog's own write is never abandoned: its outcome would be unknown. Esc is
        // Cancel: the typed values and any solved preview are dropped, and nothing was written.
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if (close || escape || modal.should_close()) && !busy {
            self.components = None;
            return;
        }
        let owner = self.components.as_ref().and_then(Catalog::owner);
        if let Some(query) = next {
            self.read_components(query, None);
        }
        if let (Some(owner), Some(values)) = (owner, solve) {
            self.solve_end_plate(owner, values);
        }
        if let (Some(owner), Some(values)) = (owner, apply) {
            self.commit_end_plate(owner, values);
        }
    }
}

/// The two typed values, the Preview action and what the engine answered for them.
fn edit_form(
    ui: &mut egui::Ui,
    form: &mut Form,
    plate: ElementId,
    snapshot: Option<&ViewSnapshot>,
    busy: bool,
    current: bool,
    solve: &mut Option<EndPlateValues>,
) {
    let palette = crate::theme::Palette::current(ui);
    ui.separator();
    ui.label("Through the owner only the station intervals and the single gauge change.");
    crate::kit::mark_next_tooltip(
        ui,
        "Distances between neighbouring stations along the row: 5*78.5, or comma-separated.",
    );
    let intervals = crate::kit::prop_text(ui, "Intervals, mm", &mut form.intervals).on_hover_text(
        "Distances between neighbouring stations along the row: 5*78.5, or comma-separated.",
    );
    if std::mem::take(&mut form.focus) {
        intervals.request_focus();
    }
    let gauge = crate::kit::prop_text(ui, "Gauge, mm", &mut form.gauge);
    let enter = |ui: &egui::Ui, response: &egui::Response| {
        response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    };
    // Enter in a field and the Preview button ask the same thing, and neither asks while the
    // catalog's own write runs.
    if intervals.changed() || gauge.changed() {
        form.edited();
    }
    let asked = ui
        .add_enabled(!busy && current, egui::Button::new("Preview"))
        .clicked()
        || (!busy && current && (enter(ui, &intervals) || enter(ui, &gauge)));
    if asked {
        match form.values() {
            Ok(values) => *solve = Some(values),
            Err(message) => {
                // A local syntax error keeps the worker out of it and names its field.
                form.answer = Answer::Refused(ToolError::local("INVALID_ARGUMENT", message));
                intervals.request_focus();
            }
        }
    }
    match &form.answer {
        Answer::Unsolved => {
            ui.label("Not solved yet. Preview asks the engine what these values drill.");
        }
        Answer::Solving(..) => {
            ui.spinner();
            ui.label("Solving on the model worker…");
        }
        Answer::Solved(_) => {
            ui.label(if form.changed() {
                "Solved. Nothing is written until Apply."
            } else {
                "Solved. These are the stored values, so there is nothing to apply."
            });
        }
        Answer::Refused(error) => {
            ui.colored_label(palette.error, format!("{} · {}", error.code, error.message));
        }
    }
    if let Some(preview) = form.solved() {
        ui.label(format!(
            "Stations   {}   ·   {} columns   ·   intervals {} mm",
            preview.stations,
            preview.columns,
            format_distances(&preview.spacings_mm)
        ));
        ui.label(format!(
            "Holes   {} in the plate   ·   {} in the connected members",
            preview.plate_holes.len(),
            preview.member_holes
        ));
        ui.label(format!("Bolt length   {} mm", mm_text(preview.length_mm)));
        schematic(ui, snapshot, plate, preview, palette);
    }
}

/// The margin around the plate inside its schematic.
const MARGIN: f32 = 4.0;

/// The plate as the displayed snapshot shows it, with the holes the edit would cut, drawn in
/// the plate's own frame: the polygons are the engine's, nothing is recomputed here.
fn schematic(
    ui: &mut egui::Ui,
    snapshot: Option<&ViewSnapshot>,
    plate: ElementId,
    preview: &EndPlatePreview,
    palette: crate::theme::Palette,
) {
    let Some(plate) = snapshot.and_then(|snapshot| plate_box(snapshot, plate)) else {
        ui.label("The displayed model carries no flat plate to draw the holes on.");
        return;
    };
    let [[x0, y0, _], [x1, y1, _]] = plate;
    let (wide, tall) = ((x1 - x0).abs(), (y1 - y0).abs());
    let fit = f64::from((ui.available_width() - 2. * MARGIN).clamp(120.0, 240.0));
    let scale = (fit / wide).min(300. / tall);
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    let (response, painter) = ui.allocate_painter(
        egui::vec2(
            (wide * scale) as f32 + 2. * MARGIN,
            (tall * scale) as f32 + 2. * MARGIN,
        ),
        egui::Sense::hover(),
    );
    let (centre, middle) = (response.rect.center(), [(x0 + x1) / 2., (y0 + y1) / 2.]);
    let at = |local: [f64; 2]| schematic_point(local, middle, scale, centre);
    painter.rect(
        egui::Rect::from_two_pos(at([x0, y1]), at([x1, y0])),
        0.0,
        palette.surface,
        egui::Stroke::new(1.0, palette.ink),
        egui::StrokeKind::Inside,
    );
    for hole in &preview.plate_holes {
        let points = hole
            .polygon_mm
            .iter()
            .map(|point| at(*point))
            .collect::<Vec<_>>();
        if points.len() >= 3 && points.iter().all(|point| point.is_finite()) {
            painter.add(egui::Shape::convex_polygon(
                points,
                palette.link.gamma_multiply(0.35),
                egui::Stroke::new(1.0, palette.link),
            ));
        }
    }
}

/// The element-local box of a flat plate as the displayed snapshot carries it: the frame of
/// the solved hole polygons. A bent or lofted plate has no such box on show.
fn plate_box(snapshot: &ViewSnapshot, plate: ElementId) -> Option<Bounds> {
    let entry = snapshot.element(&plate)?;
    if steel::kernel::ruled::is_loft_face_table(&entry.full_face_table) {
        return None;
    }
    snapshot.mesh(&entry.full.mesh_digest)?.local_bounds()
}

/// A plate-local point at `scale` pixels per millimetre: the plate box's `middle` lands on
/// `centre`, local +Y runs up the screen.
fn schematic_point(
    local: [f64; 2],
    middle: [f64; 2],
    scale: f64,
    centre: egui::Pos2,
) -> egui::Pos2 {
    egui::pos2(
        (f64::from(centre.x) + (local[0] - middle[0]) * scale) as f32,
        (f64::from(centre.y) - (local[1] - middle[1]) * scale) as f32,
    )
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::app::tests::{app_frame, click, deliver, headless, refreshed};
    use beamcraft_commands::worker::SolvedHole;

    const OWNER: &str = "019a7bf0-0000-7000-8000-000000964001";
    const PLATE: &str = "019a7bf0-0000-7000-8000-000000964003";

    fn id(text: &str) -> ElementId {
        ElementId::parse(text).unwrap()
    }

    fn row() -> EndPlateView {
        EndPlateView {
            rib: None,
            owner: id(OWNER),
            name: "EP".into(),
            column: id("019a7bf0-0000-7000-8000-00000096400a"),
            beam: id("019a7bf0-0000-7000-8000-00000096400b"),
            plate: id(PLATE),
            weld: id("019a7bf0-0000-7000-8000-00000096400c"),
            group: id("019a7bf0-0000-7000-8000-00000096400d"),
            spacings_mm: vec![200.0],
            gauge_mm: 130.0,
        }
    }

    #[test]
    fn rib_edits_keep_the_other_leg_and_shape_and_reject_bad_sizes() {
        let rib = RibSize {
            id: id("019a7bf0-0000-7000-8000-000000966001"),
            shape: "triangle".into(),
            length_mm: 625.0,
            depth_mm: 300.000_123,
        };
        let mut draft = RibDraft::stored(&rib);
        assert_eq!(draft.edit(&rib), Ok(None));
        draft.length = "800".into();
        let edit = draft.edit(&rib).unwrap().unwrap();
        assert_eq!(edit.target_id, rib.id);
        assert_eq!(edit.length_mm, Some(800.0));
        assert_eq!(edit.depth_mm, None);
        assert_eq!(edit.shape, None);
        for bad in ["0", "-1", "NaN", "1e90", ""] {
            draft.depth = bad.into();
            assert!(draft.edit(&rib).is_err());
        }
    }

    fn preview() -> EndPlatePreview {
        EndPlatePreview {
            sequence: 9,
            stations: 2,
            columns: 2,
            spacings_mm: vec![200.0],
            length_mm: 50.0,
            plate_holes: vec![SolvedHole {
                part: id(PLATE),
                polygon_mm: vec![[20., 50.], [30., 50.], [25., 60.]],
            }],
            member_holes: 2,
        }
    }

    /// The worker's acknowledgement of the owner's edit, made in the revision `manifest`
    /// names, sequence 10.
    fn acknowledged(manifest: &str, replayed: bool) -> ChangedElement {
        ChangedElement {
            id: id(OWNER),
            revision: beamcraft_commands::catalog::Revision {
                id: "019a7bf0-0000-7000-8000-00000096400e".into(),
                manifest: manifest.to_owned(),
                sequence: 10,
            },
            replayed,
        }
    }

    /// The solve of the typed change `5*78.5` at gauge 170: six stations, two columns, and
    /// so twelve holes on each host.
    fn twelve() -> EndPlatePreview {
        let hole = |x: f64, y: f64| SolvedHole {
            part: id(PLATE),
            polygon_mm: vec![[x - 5.5, y], [x + 5.5, y], [x, y + 5.5]],
        };
        EndPlatePreview {
            sequence: 9,
            stations: 6,
            columns: 2,
            spacings_mm: vec![78.5; 5],
            length_mm: 50.0,
            plate_holes: [20.0, 190.0]
                .into_iter()
                .flat_map(|x| (0..6).map(move |i| hole(x, 55.0 + i as f64 * 78.5)))
                .collect(),
            member_holes: 12,
        }
    }

    fn catalog() -> Catalog {
        Catalog {
            manifest: ContentDigest::from_bytes([7; 32]),
            cancel: Cancellation::default(),
            state: State::Ready(Ok(vec![row()])),
            listing: false,
            focus: false,
            form: None,
            commit: None,
            reread: false,
            acknowledged: None,
            note: None,
        }
    }

    /// Opens the catalog of the single owner on the revision the window shows.
    fn show(app: &mut App) {
        let manifest = app.loaded.as_ref().unwrap().snapshot.pin().revision();
        let mut catalog = catalog();
        catalog.manifest = manifest;
        catalog.form = Some(Form::stored(&row()));
        app.components = Some(catalog);
    }

    /// A window that shows one revision, with the catalog of the single owner on it.
    fn window() -> Option<App> {
        let mut app = headless()?;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        app.text = true;
        deliver(&mut app, refreshed(1));
        show(&mut app);
        Some(app)
    }

    /// The manifest digest of the revision the window shows.
    fn on_screen(app: &App) -> ContentDigest {
        app.loaded.as_ref().unwrap().snapshot.pin().revision()
    }

    /// Puts the owner's write in flight and returns the sender of its acknowledgement.
    fn writing(app: &mut App) -> std::sync::mpsc::Sender<Committing> {
        let (tx, rx) = channel();
        app.components.as_mut().unwrap().commit = Some(rx);
        tx
    }

    /// Puts a reload in flight that never lands by itself, and returns its sender: while the
    /// test holds it the window is reloading, without a thread that could land early.
    fn reloading(app: &mut App) -> std::sync::mpsc::Sender<crate::source::Reloaded> {
        let (tx, rx) = channel();
        app.reload_job = Some(rx);
        tx
    }

    /// Acknowledges the owner's edit, made in the revision `manifest` names, as the catalog's
    /// polling sees it while the window shows the revision it was opened on. Leaves the
    /// window reloading to show the edit. No frame and no thread are involved; keep the
    /// returned sender until the reload should land.
    fn acknowledged_edit(
        app: &mut App,
        manifest: &str,
    ) -> std::sync::mpsc::Sender<crate::source::Reloaded> {
        let shown = on_screen(app);
        writing(app)
            .send(Ok(acknowledged(manifest, false)))
            .unwrap();
        let catalog = app.components.as_mut().unwrap();
        assert!(matches!(catalog.poll(Some(shown)), Polled::Written(_)));
        assert!(catalog.reread);
        reloading(app)
    }

    /// Lands the reload with the synthetic revision `refreshed` carries, starting no other.
    fn landed(app: &mut App) {
        app.reload_queued = false;
        deliver(app, refreshed(1));
    }

    /// The labels of the catalog's dialog after one more frame with `events`.
    fn labels(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<String> {
        app_frame(app, ctx, events)
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    }

    #[test]
    fn the_form_reads_what_detailers_type_and_names_what_it_cannot() {
        let mut form = Form::stored(&row());
        // The stored layout comes back the way the properties show it.
        assert_eq!(form.intervals, "200");
        assert_eq!(form.gauge, "130");
        form.intervals = " 5*78.5 100 ".into();
        form.gauge = "170.5".into();
        assert_eq!(
            form.values().unwrap(),
            EndPlateValues {
                spacings_mm: vec![78.5, 78.5, 78.5, 78.5, 78.5, 100.0],
                gauge_mm: 170.5,
            }
        );
        form.gauge = "170 mm".into();
        assert!(form.values().unwrap_err().starts_with("Gauge: "));
        form.gauge = "1e400".into();
        assert!(form.values().unwrap_err().starts_with("Gauge: "));
        form.gauge = "170".into();
        form.intervals = "soon".into();
        assert!(form.values().unwrap_err().starts_with("Intervals: "));
        form.intervals = "200".into();
        assert_eq!(form.values().unwrap().gauge_mm, 170.0);
    }

    #[test]
    fn an_edit_drops_the_answer_so_apply_needs_a_new_solve() {
        let mut form = Form::stored(&row());
        assert!(form.solved().is_none());
        // The stored layout is no change; a typed gauge is.
        assert!(!form.changed());
        form.gauge = "170".into();
        assert!(form.changed());
        let (tx, rx) = channel();
        form.answer = Answer::Solving(Cancellation::default(), rx);
        tx.send(Ok(preview())).unwrap();
        assert!(form.poll_answer());
        assert!(form.solved().is_some() && form.focus_apply);
        // Asked again, then typed on: the pending solve is cancelled and nothing is solved.
        let (tx, rx) = channel();
        let cancel = Cancellation::default();
        form.answer = Answer::Solving(cancel.clone(), rx);
        form.edited();
        assert!(cancel.is_cancelled());
        assert!(form.solved().is_none());
        // The answer that still arrives belongs to values the form no longer shows: nobody
        // listens for it any more, and nothing is solved.
        assert!(tx.send(Ok(preview())).is_err());
        assert!(!form.poll_answer());
        assert!(form.solved().is_none());
    }

    #[test]
    fn a_refusal_keeps_the_form_editable_and_apply_closed() {
        let mut form = Form::stored(&row());
        let (tx, rx) = channel();
        form.answer = Answer::Solving(Cancellation::default(), rx);
        tx.send(Err(ToolError::local(
            "INVALID_ARGUMENT",
            "the holes do not fit",
        )))
        .unwrap();
        assert!(!form.poll_answer());
        let Answer::Refused(error) = &form.answer else {
            panic!("expected the engine's refusal")
        };
        assert_eq!(error.code, "INVALID_ARGUMENT");
        assert!(form.solved().is_none() && !form.focus_apply);
        // The typed values are untouched by the refusal.
        assert_eq!(form.values().unwrap().gauge_mm, 130.0);
        // A worker that stops is a refusal too, never a success.
        let (tx, rx) = channel();
        drop(tx);
        form.answer = Answer::Solving(Cancellation::default(), rx);
        assert!(!form.poll_answer());
        assert!(
            matches!(form.answer, Answer::Refused(error) if error.code == "BACKEND_UNAVAILABLE")
        );
    }

    #[test]
    fn an_acknowledged_edit_is_read_again_and_a_lost_result_asks_for_a_reload() {
        let shown = ContentDigest::from_bytes([7; 32]);
        let mut catalog = catalog();
        assert!(matches!(catalog.poll(Some(shown)), Polled::None));
        // The single owner's form appears with the stored values.
        let form = catalog.form.as_ref().unwrap();
        assert_eq!(
            (form.intervals.as_str(), form.gauge.as_str()),
            ("200", "130")
        );
        // The edit is acknowledged: the window reloads, and until the owner is read again the
        // note claims only what happened.
        let (tx, rx) = channel();
        tx.send(Ok(acknowledged(&shown.to_string(), false)))
            .unwrap();
        catalog.commit = Some(rx);
        let Polled::Written(written) = catalog.poll(Some(shown)) else {
            panic!("expected the acknowledged edit")
        };
        assert_eq!(written.id, id(OWNER));
        assert!(catalog.reread && catalog.commit.is_none());
        assert_eq!(catalog.note, Some(Ok("Applied: revision 10.".into())));
        assert_eq!(catalog.owner(), Some(id(OWNER)));
        // While the edit is awaited, nothing readable on screen is no mismatch either: the wait
        // ends without reading, and the note keeps claiming only what happened.
        assert!(matches!(catalog.poll(None), Polled::None));
        assert_eq!(catalog.owner(), Some(id(OWNER)));
        // The acknowledged revision lands: the owner is read again from it, and the note
        // names it.
        let Some(EndPlateQuery::Owner(owner)) = catalog.settled(Some(shown)) else {
            panic!("expected the owner to be read again")
        };
        assert_eq!(owner, id(OWNER));
        assert!(!catalog.reread);
        assert_eq!(
            catalog.note,
            Some(Ok(
                "Applied: revision 10. The values below are read back from the stored record \
                 of that revision."
                    .into()
            ))
        );
        // A refusal explains itself and asks for nothing.
        let (tx, rx) = channel();
        tx.send(Err(ToolError::local(
            "DEPENDENCY_CONFLICT",
            "the joint is approved",
        )))
        .unwrap();
        catalog.commit = Some(rx);
        assert!(matches!(catalog.poll(Some(shown)), Polled::None));
        assert_eq!(
            catalog.note,
            Some(Err("DEPENDENCY_CONFLICT · the joint is approved".into()))
        );
        // A lost result asks the window to reload; it never claims a rollback.
        let (tx, rx) = channel();
        tx.send(Err(ToolError::local("OUTCOME_UNKNOWN", "lost")))
            .unwrap();
        catalog.commit = Some(rx);
        assert!(matches!(catalog.poll(Some(shown)), Polled::Unknown));
        // A replay wrote nothing and says so.
        let (tx, rx) = channel();
        tx.send(Ok(acknowledged(&shown.to_string(), true))).unwrap();
        catalog.commit = Some(rx);
        assert!(matches!(catalog.poll(Some(shown)), Polled::Written(_)));
        assert_eq!(
            catalog.note,
            Some(Ok(
                "Nothing was written: the record already held these values.".into()
            ))
        );
    }

    #[test]
    fn the_note_never_passes_another_revision_off_as_the_one_the_edit_made() {
        let (made, later) = (
            ContentDigest::from_bytes([7; 32]),
            ContentDigest::from_bytes([8; 32]),
        );
        let mut catalog = catalog();
        let edit = |catalog: &mut Catalog, manifest: &str, replayed: bool| {
            let (tx, rx) = channel();
            tx.send(Ok(acknowledged(manifest, replayed))).unwrap();
            catalog.commit = Some(rx);
            assert!(matches!(catalog.poll(Some(made)), Polled::Written(_)));
            assert!(catalog.reread);
        };
        // Another revision landed after the edit: the owner is read from it, and the note does
        // not claim its values are the ones the edit stored.
        edit(&mut catalog, &made.to_string(), false);
        let Some(EndPlateQuery::Owner(owner)) = catalog.settled(Some(later)) else {
            panic!("expected the owner to be read again")
        };
        assert_eq!(owner, id(OWNER));
        assert!(!catalog.reread);
        assert_eq!(
            catalog.note,
            Some(Ok(
                "Applied: revision 10. The model now shows a different revision: the values \
                 below are read from it and may differ from those of that edit."
                    .into()
            ))
        );
        // A failed reload puts no revision on screen: nothing is read, the wait ends so that
        // the typed mismatch can show, and the note still claims only what happened.
        edit(&mut catalog, &made.to_string(), false);
        assert!(catalog.settled(None).is_none());
        assert!(!catalog.reread);
        assert_eq!(catalog.note, Some(Ok("Applied: revision 10.".into())));
        // A reply without a well-formed digest cannot be matched to the screen: the note
        // names no revision for the values.
        edit(&mut catalog, "not a digest", false);
        assert!(catalog.settled(Some(later)).is_some());
        assert_eq!(
            catalog.note,
            Some(Ok(
                "Applied: revision 10. The values below are read back from the revision now \
                 on screen."
                    .into()
            ))
        );
        // A replay wrote nothing, whichever revision landed.
        edit(&mut catalog, &made.to_string(), true);
        assert!(catalog.settled(Some(later)).is_some());
        assert_eq!(
            catalog.note,
            Some(Ok(
                "Nothing was written: the record already held these values. The model now \
                 shows a different revision: the values below are read from it and may differ \
                 from those of that edit."
                    .into()
            ))
        );
        edit(&mut catalog, &made.to_string(), true);
        assert!(catalog.settled(Some(made)).is_some());
        assert_eq!(
            catalog.note,
            Some(Ok(
                "Nothing was written: the record already held these values. The values below \
                 are read back from the stored record of that revision."
                    .into()
            ))
        );
        // A catalog that no longer shows an owner reads none back: the edit is still reported,
        // and no values are promised for below.
        edit(&mut catalog, &made.to_string(), false);
        catalog.state = State::Ready(Err(ToolError::local(
            "BASE_REVISION_MISMATCH",
            "Model changed.",
        )));
        assert!(catalog.settled(Some(made)).is_none());
        assert!(catalog.settled(Some(later)).is_none());
        assert!(!catalog.reread);
        assert_eq!(catalog.note, Some(Ok("Applied: revision 10.".into())));
    }

    #[test]
    fn a_changed_model_stops_the_catalog_with_a_typed_refusal() {
        let mut catalog = catalog();
        catalog.poll(Some(ContentDigest::from_bytes([8; 32])));
        let State::Ready(Err(error)) = &catalog.state else {
            panic!("expected the typed mismatch")
        };
        assert_eq!(error.code, "BASE_REVISION_MISMATCH");
        assert!(catalog.owner().is_none());
        assert!(catalog.cancel.is_cancelled());
    }

    #[test]
    fn the_own_write_is_not_judged_against_the_head_it_moves_until_it_answers() {
        let later = ContentDigest::from_bytes([8; 32]);
        let mut catalog = catalog();
        // The watcher's reload of the commit landed before the acknowledgement was polled: the
        // revision on screen is not the catalog's, and nothing is judged yet.
        let (tx, rx) = channel();
        catalog.commit = Some(rx);
        assert!(matches!(catalog.poll(Some(later)), Polled::None));
        assert!(catalog.owner().is_some() && !catalog.cancel.is_cancelled());
        tx.send(Ok(acknowledged(&later.to_string(), false)))
            .unwrap();
        assert!(matches!(catalog.poll(Some(later)), Polled::Written(_)));
        assert!(catalog.reread && catalog.owner().is_some());
        // Refused instead, after the model moved on: the refusal is shown, and then the model
        // on screen is a changed one.
        let mut catalog = self::catalog();
        let (tx, rx) = channel();
        catalog.commit = Some(rx);
        assert!(matches!(catalog.poll(Some(later)), Polled::None));
        tx.send(Err(ToolError::local("NOT_FOUND", "gone"))).unwrap();
        assert!(matches!(catalog.poll(Some(later)), Polled::None));
        assert_eq!(catalog.note, Some(Err("NOT_FOUND · gone".into())));
        assert!(matches!(catalog.poll(Some(later)), Polled::None));
        let State::Ready(Err(error)) = &catalog.state else {
            panic!("expected the typed mismatch")
        };
        assert_eq!(error.code, "BASE_REVISION_MISMATCH");
    }

    #[test]
    fn the_schematic_keeps_the_plate_upright_at_one_scale() {
        // A 210 × 500 plate at half a pixel per millimetre around its own centre.
        let centre = egui::pos2(50., 100.);
        let at = |x: f64, y: f64| schematic_point([x, y], [0., 0.], 0.5, centre);
        // Local +Y runs up the screen: the top-left corner is above and left of the centre.
        assert_eq!(at(-105., 250.), egui::pos2(-2.5, -25.));
        assert_eq!(at(105., -250.), egui::pos2(102.5, 225.));
        assert_eq!(at(0., 0.), centre);
    }

    fn escape() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn form_of(app: &App) -> &Form {
        app.components.as_ref().unwrap().form.as_ref().unwrap()
    }

    #[test]
    fn escape_drops_a_changed_rib_without_dispatch() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let shown = on_screen(&app);
        let reloads = app.reloads;
        let catalog = app.components.as_mut().unwrap();
        let mut row = row();
        row.rib = Some(RibSize {
            id: id("019a7bf0-0000-7000-8000-000000966001"),
            shape: "triangle".into(),
            length_mm: 650.,
            depth_mm: 300.,
        });
        catalog.state = State::Ready(Ok(vec![row]));
        catalog.form.as_mut().unwrap().rib = Some(RibDraft {
            length: "800".into(),
            depth: "400".into(),
        });
        labels(&mut app, &ctx, vec![]);
        assert!(app.components.as_ref().unwrap().commit.is_none());
        labels(&mut app, &ctx, vec![escape()]);
        assert!(app.components.is_none());
        assert_eq!(on_screen(&app), shown);
        assert_eq!(app.reloads, reloads);
    }

    #[test]
    fn escape_cancels_a_solved_change_without_a_write_or_a_reload() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let shown = on_screen(&app);
        let reloads = app.reloads;
        // The dialog names the owner, the two typed values, and Preview, Apply and Cancel.
        for expected in [
            "Component catalog",
            "Intervals, mm",
            "Gauge, mm",
            "Preview",
            "Apply",
            "Cancel",
            "EP",
        ] {
            assert!(
                labels(&mut app, &ctx, vec![])
                    .iter()
                    .any(|label| label == expected),
                "{expected}"
            );
        }
        // An unsolved form cancels.
        assert!(form_of(&app).solved().is_none());
        labels(&mut app, &ctx, vec![escape()]);
        assert!(app.components.is_none());

        // A solved change cancels the same way. The user typed another layout and the engine
        // solved exactly that: Apply is open and holds the focus.
        show(&mut app);
        let (tx, rx) = channel();
        {
            let catalog = app.components.as_mut().unwrap();
            let form = catalog.form.as_mut().unwrap();
            (form.intervals, form.gauge) = ("5*78.5".into(), "170".into());
            form.answer = Answer::Solving(Cancellation::default(), rx);
        }
        tx.send(Ok(twelve())).unwrap();
        labels(&mut app, &ctx, vec![]);
        let form = form_of(&app);
        assert!(form.changed());
        let solved = form.solved().unwrap();
        assert_eq!(solved.spacings_mm, form.values().unwrap().spacings_mm);
        assert_eq!((solved.stations, solved.columns), (6, 2));
        assert!(app.components.as_ref().unwrap().commit.is_none());
        labels(&mut app, &ctx, vec![escape()]);
        assert!(app.components.is_none());
        // Nothing was written and nothing was reloaded: the window shows the same revision.
        assert_eq!(app.reloads, reloads);
        assert!(app.reload_job.is_none() && !app.reload_queued);
        assert_eq!(on_screen(&app), shown);
    }

    #[test]
    fn escape_never_abandons_the_catalogs_own_write() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        // While the owner's write runs, the dialog stays: its outcome would be unknown.
        let tx = writing(&mut app);
        labels(&mut app, &ctx, vec![]);
        labels(&mut app, &ctx, vec![escape()]);
        assert!(app.components.is_some());
        assert!(
            labels(&mut app, &ctx, vec![])
                .iter()
                .any(|label| label == "Writing one revision…")
        );
        // "All end plates" would replace the catalog and drop the acknowledgement, so it
        // waits like Cancel: a pointer click on it changes nothing.
        let (_, button) = app_frame(&mut app, &ctx, vec![])
            .into_iter()
            .find(|(label, _)| label == "All end plates")
            .unwrap();
        app_frame(&mut app, &ctx, click(button));
        let catalog = app.components.as_ref().unwrap();
        assert!(!catalog.listing && catalog.commit.is_some() && !catalog.reread);
        // The acknowledgement arrives while the store watcher's reload of the written head is
        // in flight. The dialog keeps the form, waits for that revision and queues its own
        // reload. No thread is started that could land early.
        let hold = reloading(&mut app);
        let shown = on_screen(&app);
        tx.send(Ok(acknowledged(&shown.to_string(), false)))
            .unwrap();
        let acknowledged = labels(&mut app, &ctx, vec![escape()]);
        let catalog = app.components.as_ref().unwrap();
        assert!(catalog.reread && catalog.commit.is_none() && catalog.owner().is_some());
        assert!(app.reload_job.is_some() && app.reload_queued);
        assert!(
            acknowledged
                .iter()
                .any(|label| label == "Reading the revision that was written…")
        );
        drop(hold);
    }

    /// The store watcher reloads the window for every committed head within half a second, the
    /// one the catalog's own write commits included. That reload can start before the write's
    /// acknowledgement is polled, and its message can arrive after the owner was read again.
    /// Neither is another writer. Only the window takes part: nothing reads the store beside it.
    #[test]
    fn the_reload_the_catalogs_own_commit_triggers_is_not_a_changed_model() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let shown = on_screen(&app);
        let no_mismatch = |frame: &[String]| {
            frame
                .iter()
                .all(|label| !label.starts_with("BASE_REVISION_MISMATCH"))
        };
        let exact = "Applied: revision 10. The values below are read back from the stored \
                     record of that revision.";
        // The write is still running when the watcher's reload of the head it commits starts.
        let tx = writing(&mut app);
        let watch = reloading(&mut app);
        let written = labels(&mut app, &ctx, vec![]);
        let catalog = app.components.as_ref().unwrap();
        assert!(catalog.commit.is_some() && catalog.owner().is_some());
        assert!(no_mismatch(&written), "{written:?}");
        assert!(written.iter().any(|label| label == "Writing one revision…"));
        // The acknowledgement is polled while that reload still runs: the catalog waits for the
        // revision it wrote and queues its own reload behind it.
        tx.send(Ok(acknowledged(&shown.to_string(), false)))
            .unwrap();
        let waiting = labels(&mut app, &ctx, vec![]);
        assert!(app.reload_job.is_some() && app.reload_queued);
        assert!(waiting.iter().any(|label| label == "Applied: revision 10."));
        assert!(no_mismatch(&waiting), "{waiting:?}");
        // Both reloads land on the written revision: the owner is read again from it, and the
        // note names that revision.
        drop(watch);
        landed(&mut app);
        let read = labels(&mut app, &ctx, vec![]);
        let catalog = app.components.as_ref().unwrap();
        assert!(!catalog.reread && catalog.manifest == shown);
        assert_eq!(catalog.note, Some(Ok(exact.to_owned())));
        assert!(no_mismatch(&read), "{read:?}");
        // What comes back is the stored layout of that revision: the typed values, and so
        // nothing left to apply.
        let mut stored = row();
        stored.spacings_mm = vec![78.5; 5];
        stored.gauge_mm = 170.0;
        let (read, rx) = channel();
        read.send(Ok(vec![stored])).unwrap();
        app.components.as_mut().unwrap().state = State::Loading(rx);
        let form = labels(&mut app, &ctx, vec![]);
        assert_eq!(
            (
                form_of(&app).intervals.as_str(),
                form_of(&app).gauge.as_str()
            ),
            ("5*78.5", "170")
        );
        assert!(!form_of(&app).changed());
        assert!(no_mismatch(&form), "{form:?}");
        // The watcher's message for the same commit arrives only now. The revision it brings
        // is the catalog's own, so the read-back form stands.
        let late = reloading(&mut app);
        let held = labels(&mut app, &ctx, vec![]);
        assert!(no_mismatch(&held), "{held:?}");
        drop(late);
        landed(&mut app);
        let after = labels(&mut app, &ctx, vec![]);
        assert!(no_mismatch(&after), "{after:?}");
        let catalog = app.components.as_ref().unwrap();
        assert!(catalog.owner().is_some());
        assert_eq!(catalog.note, Some(Ok(exact.to_owned())));
    }

    /// Lands the reload on another revision, as when another process committed while the
    /// catalog was open. No other reload starts.
    fn landed_elsewhere(app: &mut App) {
        let pin = beamcraft_engine::ViewPin::new(
            beamcraft_model::digest::Sha256::digest(b"another revision").unwrap(),
            2,
        );
        let snapshot = beamcraft_engine::ViewSnapshot::build(
            pin,
            beamcraft_engine::synthetic::plate_scene(1, false).unwrap(),
            &beamcraft_engine::Limits::default(),
        )
        .unwrap();
        let scene =
            crate::scene::Scene::from_snapshot(&snapshot, beamcraft_engine::Representation::Full)
                .unwrap();
        app.reload_queued = false;
        deliver(
            app,
            crate::source::Reloaded {
                scene: Ok(crate::source::Refreshed::New(Box::new((snapshot, scene)))),
                ..refreshed(1)
            },
        );
    }

    /// A reload in flight is no verdict: Preview and Apply are closed until it lands, and only
    /// the revision it brings decides whether the model changed.
    #[test]
    fn a_reload_decides_by_what_it_lands_on_and_closes_the_form_until_then() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let shown = on_screen(&app);
        {
            let catalog = app.components.as_mut().unwrap();
            let form = catalog.form.as_mut().unwrap();
            form.gauge = "170".into();
            form.answer = Answer::Solved(Box::new(twelve()));
        }
        let press = |app: &mut App, name: &str| {
            let (_, button) = app_frame(app, &ctx, vec![])
                .into_iter()
                .find(|(label, _)| label == name)
                .unwrap();
            app_frame(app, &ctx, click(button));
        };
        // The same revision again, as after the `R` key. While it loads, pointer clicks on
        // Preview and Apply start nothing, whichever way a started write would have answered.
        let same = reloading(&mut app);
        let held = labels(&mut app, &ctx, vec![]);
        assert!(
            held.iter()
                .all(|label| !label.starts_with("BASE_REVISION_MISMATCH"))
        );
        press(&mut app, "Preview");
        press(&mut app, "Apply");
        let catalog = app.components.as_ref().unwrap();
        assert!(catalog.commit.is_none() && catalog.note.is_none());
        assert!(form_of(&app).solved().is_some());
        // It brought the same revision: nothing changed, and the solved form still applies.
        drop(same);
        landed(&mut app);
        press(&mut app, "Apply");
        let catalog = app.components.as_ref().unwrap();
        assert!(catalog.commit.is_some() || catalog.note.is_some());
        assert_eq!(catalog.manifest, shown);

        // Another process committed, and the watcher's reload is in flight: the form on screen
        // still belongs to the revision it was filled from.
        show(&mut app);
        let other = reloading(&mut app);
        let held = labels(&mut app, &ctx, vec![]);
        assert!(
            held.iter()
                .all(|label| !label.starts_with("BASE_REVISION_MISMATCH"))
        );
        assert!(app.components.as_ref().unwrap().owner().is_some());
        // That revision lands: the typed refusal, and the typed values are dropped with it.
        drop(other);
        landed_elsewhere(&mut app);
        assert_ne!(on_screen(&app), shown);
        let refused = labels(&mut app, &ctx, vec![]);
        assert!(
            refused
                .iter()
                .any(|label| label.starts_with("BASE_REVISION_MISMATCH"))
        );
        let catalog = app.components.as_ref().unwrap();
        assert!(catalog.owner().is_none() && catalog.cancel.is_cancelled());

        // A failed reload puts no revision on screen to compare: the refusal stands at once.
        show(&mut app);
        app.refresh_error = Some("the store is gone".into());
        let failed = labels(&mut app, &ctx, vec![]);
        assert!(
            failed
                .iter()
                .any(|label| label.starts_with("BASE_REVISION_MISMATCH"))
        );
    }

    #[test]
    fn an_acknowledged_edit_is_read_again_from_the_revision_it_made() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let shown = on_screen(&app);
        // The edit is acknowledged and the window reloads to show the revision it was made in.
        let hold = acknowledged_edit(&mut app, &shown.to_string());
        let waiting = labels(&mut app, &ctx, vec![]);
        assert!(app.components.as_ref().unwrap().reread);
        assert!(
            waiting
                .iter()
                .any(|label| label == "Reading the revision that was written…")
        );
        // The reload lands on that revision: the owner is read again from it.
        drop(hold);
        landed(&mut app);
        labels(&mut app, &ctx, vec![]);
        let catalog = app.components.as_ref().unwrap();
        assert!(!catalog.reread && !catalog.listing);
        assert_eq!(catalog.manifest, shown);
        assert_eq!(
            catalog.note,
            Some(Ok(
                "Applied: revision 10. The values below are read back from the stored record \
                 of that revision."
                    .into()
            ))
        );
    }

    #[test]
    fn an_acknowledged_edit_is_not_passed_off_as_the_revision_now_on_screen() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let (now, made) = (on_screen(&app), ContentDigest::from_bytes([9; 32]));
        // Another writer moved the model on after the edit: the reload shows a revision other
        // than the acknowledged one.
        let hold = acknowledged_edit(&mut app, &made.to_string());
        labels(&mut app, &ctx, vec![]);
        drop(hold);
        landed(&mut app);
        labels(&mut app, &ctx, vec![]);
        let catalog = app.components.as_ref().unwrap();
        assert_eq!(catalog.manifest, now);
        let note = "Applied: revision 10. The model now shows a different revision: the values \
                    below are read from it and may differ from those of that edit.";
        assert_eq!(catalog.note, Some(Ok(note.to_owned())));
        // What that revision holds is what the form shows, under that note: not the values the
        // edit stored, and not an unsolved change of them.
        let mut stored = row();
        stored.spacings_mm = vec![100.0; 3];
        let (tx, rx) = channel();
        tx.send(Ok(vec![stored])).unwrap();
        app.components.as_mut().unwrap().state = State::Loading(rx);
        labels(&mut app, &ctx, vec![]);
        assert_eq!(form_of(&app).intervals, "3*100");
        assert!(!form_of(&app).changed());
        assert_eq!(
            app.components.as_ref().unwrap().note,
            Some(Ok(note.to_owned()))
        );
    }

    #[test]
    fn a_failed_reload_after_the_edit_reports_the_mismatch_and_reads_nothing() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let shown = on_screen(&app);
        let hold = acknowledged_edit(&mut app, &shown.to_string());
        labels(&mut app, &ctx, vec![]);
        // The reload fails: no revision of the edit reaches the screen.
        drop(hold);
        app.reload_job = None;
        app.refresh_error = Some("the store is gone".into());
        let failed = labels(&mut app, &ctx, vec![]);
        let catalog = app.components.as_ref().unwrap();
        assert!(!catalog.reread);
        let State::Ready(Err(error)) = &catalog.state else {
            panic!("expected the typed mismatch, not a form")
        };
        assert_eq!(error.code, "BASE_REVISION_MISMATCH");
        // The form of the revision from before the edit is not passed off as the applied
        // record, and nothing was read again.
        assert!(failed.iter().all(|label| label != "Intervals, mm"));
        assert!(
            failed
                .iter()
                .any(|label| label.starts_with("BASE_REVISION_MISMATCH"))
        );
        assert_eq!(catalog.note, Some(Ok("Applied: revision 10.".into())));
        // The wait is over, so the dialog closes again.
        labels(&mut app, &ctx, vec![escape()]);
        assert!(app.components.is_none());
    }

    #[test]
    fn typing_drops_the_solved_preview_until_the_values_are_solved_again() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let catalog = app.components.as_mut().unwrap();
        let form = catalog.form.as_mut().unwrap();
        form.answer = Answer::Solved(Box::new(preview()));
        labels(&mut app, &ctx, vec![]);
        assert!(form_of(&app).solved().is_some());
        // The intervals field took the keyboard focus with the form, so typing edits it.
        labels(&mut app, &ctx, vec![egui::Event::Text("5".into())]);
        let form = form_of(&app);
        assert_eq!(form.intervals, "2005");
        assert!(form.solved().is_none());
    }

    #[test]
    fn an_untouched_field_keeps_the_stored_number_at_full_precision() {
        let mut stored = row();
        // Four stations equally spaced over 392.5 mm: a repeating decimal the text rounds.
        stored.spacings_mm = vec![392.5 / 3.0; 3];
        stored.gauge_mm = 115.123456789;
        let mut form = Form::stored(&stored);
        assert_eq!(
            (form.intervals.as_str(), form.gauge.as_str()),
            ("3*130.833", "115.123")
        );
        assert!(!form.changed());
        assert_eq!(form.values().unwrap(), form.stored);
        // Editing one field leaves the other at the stored precision.
        form.gauge = "170".into();
        assert!(form.changed());
        let values = form.values().unwrap();
        assert_eq!(values.spacings_mm, form.stored.spacings_mm);
        assert_eq!(values.gauge_mm, 170.0);
        // A typed field is the typed number, at the typed precision.
        form.intervals = "130.833".into();
        assert_eq!(form.values().unwrap().spacings_mm, [130.833]);
        // Typed back to the stored text, a field is the stored number again.
        form.intervals = "3*130.833".into();
        assert_eq!(form.values().unwrap().spacings_mm, form.stored.spacings_mm);
    }

    #[test]
    fn apply_starts_a_write_only_for_values_that_differ_from_the_stored_ones() {
        let Some(mut app) = window() else {
            return;
        };
        let ctx = egui::Context::default();
        let press_apply = |app: &mut App| {
            let (_, button) = app_frame(app, &ctx, vec![])
                .into_iter()
                .find(|(label, _)| label == "Apply")
                .unwrap();
            app_frame(app, &ctx, click(button));
        };
        // The stored values, solved: there is nothing to apply, and a pointer click on the
        // closed Apply starts no write.
        app.components
            .as_mut()
            .unwrap()
            .form
            .as_mut()
            .unwrap()
            .answer = Answer::Solved(Box::new(preview()));
        press_apply(&mut app);
        assert!(app.components.as_ref().unwrap().commit.is_none());
        assert!(
            labels(&mut app, &ctx, vec![]).iter().any(|label| label
                == "Solved. These are the stored values, so there is nothing to apply.")
        );
        // A changed value, solved: Apply starts the owner's write.
        {
            let catalog = app.components.as_mut().unwrap();
            let form = catalog.form.as_mut().unwrap();
            form.gauge = "170".into();
            form.answer = Answer::Solved(Box::new(preview()));
        }
        press_apply(&mut app);
        // The write started: either it is still running, or the headless window's missing
        // store has already answered it. Before the click there was neither.
        let catalog = app.components.as_ref().unwrap();
        assert!(catalog.commit.is_some() || catalog.note.is_some());
    }
}
