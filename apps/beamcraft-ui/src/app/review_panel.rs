// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Review tabs of the Annotations inspector. A note requires an actual face hit.
//! A stage can be named even when the store has no geometry.
use super::{App, field, view_panel};
use crate::{
    command,
    edit::{Ray, pick_point_in},
    theme::Palette,
    tools::ToolError,
};
use beamcraft_commands::worker::review::{self, Details, Edit, Row};
use beamcraft_engine::views::{ModelView, Projection};
use beamcraft_host::control::Cancellation;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

#[derive(Default, PartialEq, Copy, Clone)]
enum Tab {
    #[default]
    Markup,
    Notes,
    Inputs,
}

struct Hit {
    target: String,
    point: [f64; 3],
    camera: String,
    base: String,
}

#[derive(Default)]
pub(super) struct Panel {
    tab: Tab,
    text: String,
    hit: Option<Hit>,
    scope: String,
    elements: String,
    missing: String,
    source: String,
    reason: String,
    evidence: std::collections::BTreeMap<String, String>,
    rows: Vec<Row>,
    message: Option<Result<String, String>>,
    stamp: Option<String>,
    reading: Option<Receiver<Result<Vec<Row>, ToolError>>>,
    listed: bool,
    pub(super) saving: bool,
    created: bool,
    decided: Option<String>,
}

impl Panel {
    pub(super) fn active(&self) -> bool {
        self.tab != Tab::Markup
    }
    pub(super) fn prompt(&self) -> Option<&'static str> {
        (self.tab == Tab::Notes).then_some("Pick a face to pin a note and its camera.")
    }

    pub(super) fn finish(&mut self, result: Result<(), ToolError>) {
        if result.is_ok() {
            if self.created {
                match self.tab {
                    Tab::Notes => {
                        self.hit = None;
                        self.text.clear();
                    }
                    Tab::Inputs => {
                        self.elements.clear();
                        self.missing.clear();
                        self.source.clear();
                        self.reason.clear();
                    }
                    Tab::Markup => {}
                }
            }
            if let Some(id) = self.decided.take() {
                self.evidence.remove(&id);
            }
        }
        self.saving = false;
        self.stamp = None;
        self.message = Some(
            result
                .map(|()| "Saved to the project.".to_owned())
                .map_err(|e| e.to_string()),
        );
    }

    fn read(&mut self, store: &std::path::Path, stamp: String, ui: &egui::Ui) {
        if let Some(rx) = &self.reading {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(50));
                    return;
                }
                Err(TryRecvError::Disconnected) => Err(ToolError::local(
                    "BACKEND_UNAVAILABLE",
                    "Review list unavailable.",
                )),
            };
            self.reading = None;
            match result {
                Ok(rows) => {
                    self.rows = rows;
                    self.listed = true;
                }
                Err(e) => {
                    self.rows.clear();
                    self.message = Some(Err(e.to_string()));
                }
            }
        }
        if self.saving || self.stamp.as_ref() == Some(&stamp) {
            return;
        }
        self.listed = false;
        self.stamp = Some(stamp);
        self.rows.clear();
        let store = store.to_owned();
        let (tx, rx) = channel();
        match std::thread::Builder::new()
            .name("beamcraft-review-list".into())
            .spawn(move || {
                let result = command::model_worker().and_then(|worker| {
                    let control = command::control_for(Cancellation::default())?;
                    Ok(review::list_at(&worker, &store, &control)?)
                });
                let _ = tx.send(result);
            }) {
            Ok(_) => {
                self.reading = Some(rx);
                ui.ctx().request_repaint();
            }
            Err(e) => self.message = Some(Err(e.to_string())),
        }
    }

    fn forms(&mut self, ui: &mut egui::Ui) -> Option<Edit> {
        let mut edit = None;
        match self.tab {
            Tab::Markup => return None,
            Tab::Notes => {
                field(ui, "Note", &mut self.text);
                if let Some(hit) = &self.hit {
                    let [x, y, z] = hit.point;
                    ui.label(format!("Picked ({x:.2}, {y:.2}, {z:.2}) mm"));
                    ui.small(&hit.target);
                    if ui
                        .add_enabled(!self.text.trim().is_empty(), egui::Button::new("Save note"))
                        .clicked()
                    {
                        edit = Some(Edit::Note {
                            text: self.text.clone(),
                            target: hit.target.clone(),
                            point: hit.point,
                            camera: hit.camera.clone(),
                            base: hit.base.clone(),
                        });
                    }
                } else {
                    ui.label("Pick a face in the view to capture the point and camera.");
                }
            }
            Tab::Inputs => {
                field(ui, "Stage", &mut self.scope);
                if !self.scope.is_empty()
                    && self.scope.trim() == self.scope
                    && self.listed
                    && !self.saving
                {
                    let blocked = self
                        .rows
                        .iter()
                        .any(|r| r.blocked_scope.as_ref() == Some(&self.scope));
                    ui.strong(if blocked {
                        "Blocked by missing input"
                    } else {
                        "No missing input recorded for this stage"
                    });
                }
                // The elements the missing input affects, as comma-separated ids: a blocker
                // may name them instead of a stage, or beside it.
                field(ui, "Elements", &mut self.elements);
                let elements: Vec<String> = self
                    .elements
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                // What is blocked now, each stage and element once as the listing reports
                // it; everything not named here can proceed.
                if self.listed && !self.saving {
                    let stages: std::collections::BTreeSet<&str> = self
                        .rows
                        .iter()
                        .filter_map(|r| r.blocked_scope.as_deref())
                        .collect();
                    let blocked: std::collections::BTreeSet<&str> = self
                        .rows
                        .iter()
                        .flat_map(|r| r.blocked_elements.iter().map(String::as_str))
                        .collect();
                    let stages = if stages.is_empty() {
                        "none".to_owned()
                    } else {
                        stages.into_iter().collect::<Vec<_>>().join(", ")
                    };
                    ui.label(format!("Blocked stages: {stages}"));
                    ui.label(format!("Blocked elements: {}", blocked.len()));
                }
                field(ui, "Missing", &mut self.missing);
                field(ui, "Source", &mut self.source);
                field(ui, "Reason", &mut self.reason);
                let ready = (!self.scope.is_empty() || !elements.is_empty())
                    && [&self.missing, &self.source, &self.reason]
                        .iter()
                        .all(|s| !s.trim().is_empty())
                    && self.scope.trim() == self.scope;
                if ui
                    .add_enabled(ready, egui::Button::new("Record missing input"))
                    .clicked()
                {
                    edit = Some(Edit::Block {
                        scope: self.scope.clone(),
                        missing: self.missing.clone(),
                        source: self.source.clone(),
                        reason: self.reason.clone(),
                        elements,
                    });
                }
            }
        }
        if ui.small_button("Refresh reviews").clicked() {
            self.stamp = None;
            ui.ctx().request_repaint();
        }
        for row in &self.rows {
            if matches!(row.details, Details::Note { .. }) != (self.tab == Tab::Notes) {
                continue;
            }
            ui.push_id(&row.id, |ui| {
                ui.separator();
                let decide = |status: &str, evidence: String| Edit::Decide {
                    thread: row.id.clone(),
                    previous: row.previous.clone(),
                    status: status.into(),
                    evidence,
                };
                match &row.details {
                    Details::Note {
                        target,
                        revision,
                        point: [x, y, z],
                        camera,
                        resolved,
                        reason,
                    } => {
                        ui.strong(&row.name);
                        ui.label(&row.status);
                        if !resolved {
                            // The note keeps its pin; the target is never re-bound.
                            ui.colored_label(
                                Palette::current(ui).error,
                                format!("Unresolved target: {}", reason.as_deref().unwrap_or("")),
                            );
                        }
                        ui.label(format!("{camera} · ({x:.2}, {y:.2}, {z:.2}) mm"));
                        ui.collapsing("Placement", |ui| {
                            ui.label(format!("Target {target}"));
                            ui.label(format!("Revision {revision}"));
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (label, status) in [
                                ("Approve", "approved"),
                                ("Reject", "rejected"),
                                ("Reopen", "open"),
                            ] {
                                if row.status != status && ui.button(label).clicked() {
                                    edit = Some(decide(status, String::new()));
                                }
                            }
                        });
                    }
                    Details::Block {
                        scope,
                        missing,
                        source,
                        reason,
                        elements,
                    } => {
                        // A blocker on elements alone has no stage to title it.
                        let title = if scope.is_empty() {
                            "Elements"
                        } else {
                            scope.as_str()
                        };
                        ui.strong(format!("{title} · {}", row.status));
                        ui.label(format!("Missing {missing}"));
                        ui.label(format!("Source {source}"));
                        ui.label(format!("Reason {reason}"));
                        if !elements.is_empty() {
                            ui.label(format!("Elements {}", elements.join(", ")));
                        }
                        if row.status == "open" {
                            let evidence = self.evidence.entry(row.id.clone()).or_default();
                            field(ui, "Evidence", evidence);
                            if ui
                                .add_enabled(
                                    !evidence.trim().is_empty(),
                                    egui::Button::new("Resolve"),
                                )
                                .clicked()
                            {
                                edit = Some(decide("resolved", evidence.clone()));
                            }
                        } else if ui.button("Reopen").clicked() {
                            edit = Some(decide("open", String::new()));
                        }
                    }
                }
                if !row.history.is_empty() {
                    ui.collapsing("History", |ui| {
                        ui.label("open");
                        for (state, evidence) in &row.history {
                            ui.label(format!("{state} {evidence}"));
                        }
                    });
                }
            });
        }
        edit
    }
}

impl App {
    fn review_hit(&self, ray: Ray) -> Result<Hit, String> {
        let loaded = self.loaded.as_ref().ok_or("Open a model first.")?;
        let (point, target) = pick_point_in(&loaded.snapshot, &ray)
            .map_err(|e| e.to_string())?
            .ok_or("Pick a model face.")?;
        let pane = self.views.active_pane().ok_or("Open a view first.")?;
        let (plane, span) = pane
            .camera
            .frame(self.view_origin())
            .map_err(|e| e.to_string())?;
        let (plane, rotation) = view_panel::spatial_frame(&plane).unwrap_or((plane, [0.; 2]));
        let mut view = ModelView::new(view_panel::fresh_id()?, "Review camera", plane, span);
        view.rotation_rad = rotation;
        view.projection = if pane.camera.is_orthographic() {
            Projection::Orthographic
        } else {
            Projection::Perspective
        };
        view.render_mode = pane.mode;
        view.grids_visible = pane.grids;
        let encoded = beamcraft_host::views::view_to_json(&view)
            .map_err(|e| e.to_string())?
            .encode(&beamcraft_json::Limits::DEFAULT)
            .map_err(|_| "Camera exceeds the view limit.")?;
        Ok(Hit {
            target,
            point,
            base: loaded.snapshot.pin().revision().to_string(),
            camera: String::from_utf8(encoded).map_err(|_| "Invalid camera.")?,
        })
    }

    pub(super) fn review_pick(&mut self, ray: Ray) {
        if self.annotation.review.tab != Tab::Notes {
            return;
        }
        let hit = self.review_hit(ray);
        let panel = &mut self.annotation.review;
        panel.hit = None;
        panel.message = None;
        match hit {
            Ok(h) => panel.hit = Some(h),
            Err(e) => panel.message = Some(Err(e)),
        }
    }

    pub(super) fn review_panel(&mut self, ui: &mut egui::Ui) -> bool {
        if self.source.read_only() {
            return false;
        }
        let busy = self.other_command_running();
        let stamp = self
            .loaded
            .as_ref()
            .map(|l| l.snapshot.pin().revision().to_string())
            .unwrap_or_default();
        let panel = &mut self.annotation.review;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (tab, name) in [
                    (Tab::Markup, "Markup"),
                    (Tab::Notes, "Review notes"),
                    (Tab::Inputs, "Missing inputs"),
                ] {
                    if ui.selectable_value(&mut panel.tab, tab, name).changed() {
                        self.annotation.tool = super::annotation_panel::Tool::None;
                        self.annotation.anchor = None;
                        self.annotation.leader_end = None;
                        panel.message = None;
                        panel.stamp = None;
                    }
                }
            })
        });
        if !panel.active() {
            return false;
        }
        if panel.hit.as_ref().is_some_and(|h| h.base != stamp) {
            panel.hit = None;
        }
        panel.read(&self.source.store, stamp, ui);
        if let Some(message) = &panel.message {
            match message {
                Ok(t) => {
                    ui.label(t);
                }
                Err(e) => {
                    ui.colored_label(Palette::current(ui).error, e);
                }
            }
        }
        if panel.reading.is_some() || panel.saving {
            ui.spinner();
        }
        let edit = ui
            .add_enabled_ui(!busy && panel.reading.is_none(), |ui| panel.forms(ui))
            .inner;
        if let Some(edit) = edit {
            let store = self.source.store.clone();
            panel.decided = match &edit {
                Edit::Decide { thread, .. } => Some(thread.clone()),
                _ => None,
            };
            panel.created = panel.decided.is_none();
            panel.saving = true;
            panel.message = None;
            self.run_annotation_write(false, move |worker, control| {
                review::edit_at(worker, &store, edit, control)
            });
            if self.annotation.commit_job.is_none() {
                self.annotation.review.finish(Err(ToolError::local(
                    "BACKEND_UNAVAILABLE",
                    "Could not start review operation.",
                )));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    //! Drive the real eframe inspector and viewport against a disposable CLI store.
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use crate::app::{
        App,
        tests::{app_frame, click, headless, workspace_cli},
        workbench::Bench,
    };
    use beamcraft_json::Json;
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    fn cli(store: &Path, args: &[&str]) -> Json {
        let output = std::process::Command::new(workspace_cli())
            .args(args)
            .arg("--store")
            .arg(store)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        crate::tools::decode(&output.stdout).unwrap()
    }

    struct Window {
        app: App,
        ctx: egui::Context,
    }

    impl Window {
        fn open(store: &Path) -> Self {
            let mut app = headless().expect("a native adapter is required for review acceptance");
            app.source.store = store.to_owned();
            app.text = true;
            app.reload();
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let mut window = Self { app, ctx };
            window.wait();
            assert!(window.app.loaded.is_some());
            window.app.set_bench(Bench::Annotations);
            window.wait();
            window
        }
        fn wait(&mut self) {
            let start = Instant::now();
            loop {
                app_frame(&mut self.app, &self.ctx, vec![]);
                let p = &self.app.annotation;
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "review operation timed out"
                );
                if self.app.reload_job.is_none()
                    && p.list_job.is_none()
                    && p.commit_job.is_none()
                    && p.review.reading.is_none()
                    && !self.app.other_command_running()
                {
                    assert!(
                        !matches!(p.review.message, Some(Err(_))),
                        "{:?}",
                        p.review.message
                    );
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        fn label(&mut self, name: &str) -> egui::Pos2 {
            self.wait();
            let labels = app_frame(&mut self.app, &self.ctx, vec![]);
            labels
                .iter()
                .find(|(s, _)| s == name)
                .unwrap_or_else(|| panic!("missing {name} in {labels:?}"))
                .1
        }
        fn press(&mut self, name: &str) {
            let pos = self.label(name);
            app_frame(&mut self.app, &self.ctx, click(pos));
            self.wait();
        }
        fn enter(&mut self, label: &str, value: &str) {
            let pos = self.label(label) + egui::vec2(crate::kit::LABEL_WIDTH, 0.);
            app_frame(&mut self.app, &self.ctx, click(pos));
            app_frame(
                &mut self.app,
                &self.ctx,
                vec![egui::Event::Text(value.into())],
            );
        }
    }

    #[test]
    fn review_inspector_round_trip() {
        let root = std::env::temp_dir().join(format!(
            "bc-review-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let store = root.as_path();
        let plate = cli(
            store,
            &[
                "create-plate",
                "--width",
                "1000",
                "--length",
                "500",
                "--thickness",
                "10",
                "--name",
                "Base",
            ],
        );
        let target = plate
            .get("plate")
            .unwrap()
            .get("element_id")
            .unwrap()
            .string()
            .unwrap();
        let query = |scope: &str| cli(store, &["record-list", "--scope", scope]);
        let mut win = Window::open(store);
        win.press("Missing inputs");
        win.enter("Stage", "Roof");
        win.enter("Missing", "Pitch");
        win.enter("Source", "Schedule A");
        win.enter("Reason", "Not issued");
        win.press("Record missing input");
        win.label("Blocked by missing input");
        let blocked = query("Roof");
        assert!(
            blocked
                .get("missing_input_blocked")
                .unwrap()
                .boolean()
                .unwrap()
        );
        assert!(
            !query("Base")
                .get("missing_input_blocked")
                .unwrap()
                .boolean()
                .unwrap()
        );
        assert_eq!(crate::source::load_store(store).unwrap().len(), 1);
        win.press("Review notes");
        win.enter("Note", "Check base");
        let center = win.app.views.active_pane().unwrap().body.center();
        app_frame(&mut win.app, &win.ctx, click(center));
        win.press("Save note");
        win.label("Check base");
        win.label("open");
        let initial = query("Roof");
        assert_eq!(initial.get("reviews").unwrap().array().unwrap().len(), 2);
        drop(win);

        // A real edit of the unaffected stage is still admitted while Roof is blocked.
        cli(
            store,
            &["update-element", "--id", target, "--name", "Base checked"],
        );
        assert!(
            query("Roof")
                .get("missing_input_blocked")
                .unwrap()
                .boolean()
                .unwrap()
        );
        let mut win = Window::open(store);
        win.press("Review notes");
        win.label("Check base");
        win.press("Approve");
        win.label("approved");
        win.press("Reject");
        win.label("rejected");
        win.press("Missing inputs");
        win.label("Roof · open");
        win.enter("Evidence", "Schedule B");
        win.press("Resolve");
        win.label("Roof · resolved");
        drop(win);

        assert!(
            !query("Roof")
                .get("missing_input_blocked")
                .unwrap()
                .boolean()
                .unwrap()
        );
        cli(store, &["delete-element", "--id", target]);
        assert_eq!(crate::source::load_store(store).unwrap().len(), 0);
        let mut win = Window::open(store);
        win.press("Review notes");
        win.label("Unresolved target: deleted");
        win.label("rejected");
        win.press("Missing inputs");
        win.label("Roof · resolved");
        win.press("History");
        win.label("resolved Schedule B");
        let final_state = query("Roof");
        for root in initial.get("records").unwrap().array().unwrap() {
            assert!(
                final_state
                    .get("records")
                    .unwrap()
                    .array()
                    .unwrap()
                    .contains(root)
            );
        }
    }

    /// A store of the test process with one plate: the store path and the plate's identity.
    fn project(tag: &str) -> (std::path::PathBuf, String) {
        let root = std::env::temp_dir().join(format!(
            "bc-review-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let plate = cli(
            root.as_path(),
            &[
                "create-plate",
                "--width",
                "1000",
                "--length",
                "500",
                "--thickness",
                "10",
                "--name",
                "Base",
            ],
        );
        let target = plate
            .get("plate")
            .unwrap()
            .get("element_id")
            .unwrap()
            .string()
            .unwrap()
            .to_owned();
        (root, target)
    }

    #[test]
    fn an_element_blocker_is_recorded_listed_and_resolved() {
        let (root, target) = project("elements");
        let store = root.as_path();
        let mut win = Window::open(store);
        win.press("Missing inputs");
        // No stage: the blocker names the plate the missing input affects.
        win.enter("Elements", &target);
        win.enter("Missing", "Paint");
        win.enter("Source", "Schedule A");
        win.enter("Reason", "Not ordered");
        win.press("Record missing input");
        win.label("Elements · open");
        win.label(&format!("Elements {target}"));
        // The listing names what is blocked; everything it does not name can proceed.
        win.label("Blocked stages: none");
        win.label("Blocked elements: 1");
        drop(win);
        let listed = cli(store, &["record-list", "--elements", &target]);
        assert_eq!(
            listed
                .get("elements")
                .unwrap()
                .get("blocked")
                .unwrap()
                .array()
                .unwrap()
                .len(),
            1
        );
        // A second open blocker names the same element: the listing and the inspector
        // count the element once.
        let primer = cli(
            store,
            &[
                "record-create",
                "--kind",
                "missing_input",
                "--name",
                "Primer",
                "--elements",
                &target,
                "--missing",
                "primer",
                "--source",
                "Schedule A",
                "--reason",
                "not delivered",
            ],
        );
        let primer = primer
            .get("element_id")
            .unwrap()
            .string()
            .unwrap()
            .to_owned();
        let twice = cli(store, &["record-list", "--elements", &target]);
        assert_eq!(
            twice
                .get("elements")
                .unwrap()
                .get("blocked")
                .unwrap()
                .array()
                .unwrap()
                .len(),
            1
        );
        let mut win = Window::open(store);
        win.press("Missing inputs");
        win.label("Blocked elements: 1");
        win.enter("Evidence", "Schedule B");
        win.press("Resolve");
        // One of the two is resolved; the other still blocks the element. The resolved
        // blocker still names the element it affected.
        win.label("Elements · resolved");
        win.label(&format!("Elements {target}"));
        win.label("Blocked elements: 1");
        drop(win);
        cli(
            store,
            &[
                "record-create",
                "--kind",
                "review_status",
                "--name",
                "Decision",
                "--thread",
                &primer,
                "--previous",
                &primer,
                "--status",
                "resolved",
                "--evidence",
                "Schedule C",
            ],
        );
        let mut win = Window::open(store);
        win.press("Missing inputs");
        win.label("Blocked elements: 0");
    }
}
