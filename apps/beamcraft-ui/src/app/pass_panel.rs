// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The directional pass bench (A10, upstream #769 item 6a): picks a bent plate and the pass's
//! start, sets the direction the pass runs along, its penetration depth and round diameter,
//! and cuts every flat portion the pass runs right through in one verified revision, through
//! the model worker's typed pass operation.

use super::App;
use crate::command;
use crate::edit::{Ray, coordinate_text, mm_text};
use crate::tools::ToolError;
use beamcraft_commands::worker::{CutPassEdit, PassCut, cut_by_pass_at};
use beamcraft_engine::solid::rotate_vector;
use beamcraft_host::control::Cancellation;
use beamcraft_model::id::ElementId;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// The pass bench's state between frames; everything else is on [`App`].
pub(crate) struct Panel {
    /// The picked bent plate (`--id`).
    pub(crate) part: Option<String>,
    /// Where the pass starts, as the world point the pick hit (`--point`).
    pub(crate) point: [String; 3],
    /// The direction the pass runs along (`--direction`), as typed.
    pub(crate) direction: [String; 3],
    /// `--depth` as typed: how far the pass reaches from its start.
    pub(crate) depth: String,
    /// `--diameter` as typed.
    pub(crate) diameter: String,
    /// The last committed pass, for the result section.
    pub(crate) result: Option<PassCut>,
    pub(super) commit_job: Option<Receiver<Result<PassCut, ToolError>>>,
    /// The last outcome, shown in the result section and in the status bar.
    pub(crate) note: Option<Result<String, String>>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            part: None,
            point: ["0".into(), "0".into(), "0".into()],
            direction: ["0".into(), "0".into(), "-1".into()],
            depth: "100".into(),
            diameter: "22".into(),
            result: None,
            commit_job: None,
            note: None,
        }
    }
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self::default()
    }

    pub(crate) fn busy(&self) -> bool {
        self.commit_job.is_some()
    }

    /// Forgets the picked part and the last result; the typed values stay.
    pub(super) fn clear_placement(&mut self) {
        self.part = None;
        self.result = None;
    }
}

/// One typed number of the form: a positive finite decimal, as the command takes it.
fn positive(label: &str, text: &str) -> Result<f64, String> {
    let text = text.trim();
    let parsed = text.parse::<f64>().map_err(|_| {
        format!("{label}: \"{text}\" is not a number; use a period as the decimal separator")
    })?;
    if !parsed.is_finite() {
        return Err(format!("{label}: \"{text}\" is not a finite number"));
    }
    if parsed <= 0.0 {
        return Err(format!("{label}: enter a positive number of millimetres"));
    }
    Ok(parsed)
}

/// One typed coordinate triple, as the plane and axis fields read them.
fn triple(label: &str, coords: &[String; 3]) -> Result<[f64; 3], String> {
    let mut out = [0.0; 3];
    for (slot, text) in out.iter_mut().zip(coords) {
        let text = text.trim();
        let parsed = text
            .parse::<f64>()
            .map_err(|_| format!("{label}: \"{text}\" is not a number"))?;
        if !parsed.is_finite() {
            return Err(format!("{label}: enter finite numbers"));
        }
        *slot = parsed;
    }
    Ok(out)
}

/// The element-local point and unit direction of a world line, under the part's placement:
/// the placement rotates and translates local into world, so the local frame takes the
/// conjugate rotation and the shifted point.
fn local_line(
    point: [f64; 3],
    direction: [f64; 3],
    translation_mm: [f64; 3],
    orientation_xyzw: [f64; 4],
) -> ([f64; 3], [f64; 3]) {
    let [x, y, z, w] = orientation_xyzw;
    let inverse = [-x, -y, -z, w];
    let shifted = [
        point[0] - translation_mm[0],
        point[1] - translation_mm[1],
        point[2] - translation_mm[2],
    ];
    let squared = direction.iter().map(|v| v * v).sum::<f64>();
    let norm = squared.sqrt();
    let local_direction = rotate_vector(direction, inverse);
    (
        rotate_vector(shifted, inverse),
        local_direction.map(|v| v / norm),
    )
}

/// The checked pass of the form: the picked part's element-local line and sizes, against the
/// placement the shown snapshot reports.
fn pass_request(
    panel: &Panel,
    translation_mm: [f64; 3],
    orientation_xyzw: [f64; 4],
    store: PathBuf,
    actor: Option<String>,
) -> Result<CutPassEdit, String> {
    let target = panel
        .part
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or("Pick the bent plate to drill in the model view.")?;
    let target = ElementId::parse(target).map_err(|error| error.to_string())?;
    let point = triple("Point", &panel.point)?;
    let direction = triple("Direction", &panel.direction)?;
    let squared = direction.iter().map(|v| v * v).sum::<f64>();
    if !squared.is_finite() || squared <= 0.0 {
        return Err("Direction: enter a non-zero vector".into());
    }
    let (point_mm, direction) = local_line(point, direction, translation_mm, orientation_xyzw);
    Ok(CutPassEdit {
        store,
        actor,
        target,
        point_mm,
        direction,
        depth_mm: positive("Depth", &panel.depth)?,
        diameter_mm: positive("Diameter", &panel.diameter)?,
    })
}

impl App {
    /// The first click picks the bent plate and fills the pass's start with the hit point.
    /// Only what the active view shows can be picked, and the selection switches apply, as
    /// they do to selection.
    pub(crate) fn pass_click(&mut self, ray: Ray) {
        if self.other_command_running() || self.pass.busy() {
            return;
        }
        let Some(loaded) = &self.loaded else {
            return;
        };
        let picked = match self.views.active_view() {
            _ if let Some(offered) = self.offered_part(ray) => Ok(Some(offered)),
            Some(view) => beamcraft_engine::views::pick_visible(
                &loaded.snapshot,
                view,
                ray.origin,
                ray.direction,
                self.selection.filter(),
                false,
            )
            .map(|hit| hit.map(|part| (part.element_id.to_string(), part.point_world_mm)))
            .map_err(|e| ToolError::local("PICK_REFUSED", e.to_string())),
            None => crate::edit::pick_point_in(&loaded.snapshot, &ray)
                .map(|opt| opt.map(|(point, id)| (id, point))),
        };
        match picked {
            Ok(Some((id, point))) => {
                self.pass.part = Some(id);
                // Full precision (the properties panel's form): a one-decimal rounding can
                // move the hit a few hundredths of a millimetre into the material, and a
                // start inside the entry face is refused as blind for a point the bench
                // itself filled.
                self.pass.point = point.map(coordinate_text);
                self.pass.result = None;
                self.pass.note = Some(Ok(
                    "Part picked. Set direction, depth and diameter, then Cut pass.".into(),
                ));
            }
            Ok(None) => {
                self.pass.note = Some(Err("No part was hit; aim at a model face.".into()));
            }
            Err(error) => self.pass.note = Some(Err(error.to_string())),
        }
    }

    /// Starts the verified pass write.
    pub(crate) fn start_pass_commit(&mut self) {
        if self.source.read_only() {
            return;
        }
        if self.other_command_running() {
            self.pass.note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        // A new attempt, committed or refused, supersedes the last result here.
        self.pass.result = None;
        let request = self.checked_pass_request();
        let Some(request) = request else {
            return;
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-pass-write".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    Ok(cut_by_pass_at(&worker, request, &control)?)
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.pass.commit_job = Some(rx);
                self.pass.note = None;
            }
            Err(_) => self.pass.note = Some(Err("The pass command could not be started.".into())),
        }
    }

    /// The checked request of the form, or none with the form's refusal shown: the placement
    /// comes from the snapshot the window shows, so the pass lands where the user sees it.
    fn checked_pass_request(&mut self) -> Option<CutPassEdit> {
        let parsed = self
            .pass
            .part
            .as_deref()
            .map(str::trim)
            .and_then(|id| ElementId::parse(id).ok());
        let Some(target) = parsed else {
            self.pass.note = Some(Err("Pick the bent plate to drill in the model view.".into()));
            return None;
        };
        let Some(loaded) = &self.loaded else {
            self.pass.note = Some(Err("No model is shown; open one first.".into()));
            return None;
        };
        let Some(entry) = loaded.snapshot.element(&target) else {
            self.pass.note = Some(Err(
                "The picked part is not in the shown model; reload and pick it again.".into(),
            ));
            return None;
        };
        match pass_request(
            &self.pass,
            entry.placement_mm,
            entry.orientation_xyzw,
            self.source.store.clone(),
            self.source.actor.clone(),
        ) {
            Ok(request) => Some(request),
            Err(message) => {
                self.pass.note = Some(Err(message));
                None
            }
        }
    }

    /// Drains the pass commit; a success reloads the model the viewport shows.
    pub(crate) fn poll_pass(&mut self) {
        let Some(rx) = &self.pass.commit_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The pass command ended without a result.",
            )),
        };
        self.pass.commit_job = None;
        match result {
            Ok(cut) => {
                let message = if cut.replayed {
                    "Pass replayed; the accepted revision already holds it.".to_owned()
                } else {
                    match cut.portions.len() {
                        0 => "Pass committed.".into(),
                        1 => "Pass cut 1 portion.".into(),
                        count => format!("Pass cut {count} portions."),
                    }
                };
                self.pass.result = Some(cut);
                self.pass.note = Some(Ok(message));
                self.reload();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.reload();
                }
                // The code is the verdict the user needs (`INVALID_ARGUMENT`,
                // `UNSUPPORTED_GEOMETRY`, `LIMIT_EXCEEDED`); the message says why.
                self.pass.note = Some(Err(format!("{} ({})", error.message, error.code)));
            }
        }
    }

    /// Bottom action bar for `Bench::Pass`.
    pub(crate) fn pass_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.pass.busy() || self.other_command_running();
        let done = crate::kit::actions(ui, "Cut pass", !busy, "Cancel", busy);
        if done.primary {
            self.start_pass_commit();
        }
        if done.cancel {
            self.pass.clear_placement();
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// What the directional pass tool waits for next, for the status bar.
    pub(crate) fn pass_prompt(&self) -> &'static str {
        if self.pass.part.is_none() {
            "Click the bent plate to drill: the pass starts where you click."
        } else {
            "Set the direction, depth and diameter, then create the pass."
        }
    }

    /// The inspector panel of the directional pass bench (`Bench::Pass`).
    pub(crate) fn pass_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        let palette = crate::theme::Palette::current(ui);
        ui.set_max_width(ui.available_width());
        kit::type_box(ui, crate::theme::Icon::Hole, "Directional pass");
        kit::section(ui, "pass", "Part", true, |ui| {
            kit::prop_info(ui, "Bent plate", self.pass.part.as_deref(), "—");
        });
        kit::section(ui, "pass", "Pass", true, |ui| {
            kit::prop_text(ui, "Point X, mm", &mut self.pass.point[0]);
            kit::prop_text(ui, "Point Y, mm", &mut self.pass.point[1]);
            kit::prop_text(ui, "Point Z, mm", &mut self.pass.point[2]);
            kit::prop_text(ui, "Direction X", &mut self.pass.direction[0]);
            kit::prop_text(ui, "Direction Y", &mut self.pass.direction[1]);
            kit::prop_text(ui, "Direction Z", &mut self.pass.direction[2]);
            kit::prop_text(ui, "Depth, mm", &mut self.pass.depth);
            kit::prop_text(ui, "Diameter, mm", &mut self.pass.diameter);
            kit::prop_row(ui, "", |ui| {
                if ui
                    .add_enabled(
                        self.pass.part.is_some() && !self.pass.busy(),
                        egui::Button::new("Clear picks"),
                    )
                    .clicked()
                {
                    self.pass.clear_placement();
                }
            });
        });
        kit::section(ui, "pass", "Result", true, |ui| {
            match (&self.pass.result, &self.pass.note) {
                (Some(result), _) => {
                    if result.replayed {
                        kit::prop_info(ui, "Outcome", Some("Replayed"), "");
                    }
                    if result.portions.is_empty() {
                        kit::prop_info(ui, "Portions", Some("None cut"), "");
                    }
                    for portion in &result.portions {
                        kit::prop_info(
                            ui,
                            &format!("Portion {}", portion.portion),
                            Some(&portion.operation_id),
                            "",
                        );
                        kit::prop_value(
                            ui,
                            "Centre, mm",
                            &format!(
                                "{}, {}",
                                mm_text(portion.centre_mm[0]),
                                mm_text(portion.centre_mm[1])
                            ),
                            Some("developed blank"),
                        );
                    }
                }
                (None, Some(Ok(note))) | (None, Some(Err(note))) => {
                    kit::prop_row(ui, "", |ui| {
                        ui.label(egui::RichText::new(note).size(11.0).color(
                            match self.pass.note {
                                Some(Ok(_)) => palette.muted,
                                _ => palette.error,
                            },
                        ));
                    });
                }
                (None, None) => {
                    kit::prop_info(ui, "Portions", None, "Cut a pass to see its portions");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const PLATE: &str = "0197aabb-ccdd-7ebb-9beb-59df63a5fc21";

    fn form() -> Panel {
        let mut panel = Panel::empty();
        panel.part = Some(PLATE.into());
        panel.point = ["100".into(), "50".into(), "20".into()];
        panel.direction = ["0".into(), "0".into(), "-1".into()];
        panel.depth = "40".into();
        panel.diameter = "12".into();
        panel
    }

    #[test]
    fn the_form_builds_the_typed_pass_of_the_picked_placement() {
        // The plate stands in the world XZ plane: a quarter turn about +X, set down at
        // (40, 30, 12). The world line points down; on the part it runs along the local -Y.
        let half = core::f64::consts::FRAC_1_SQRT_2;
        let request = pass_request(
            &form(),
            [40.0, 30.0, 12.0],
            [half, 0.0, 0.0, half],
            PathBuf::from("S"),
            Some("actor".into()),
        )
        .unwrap();
        assert_eq!(request.target, ElementId::parse(PLATE).unwrap());
        assert_eq!(request.actor.as_deref(), Some("actor"));
        assert_eq!(request.depth_mm, 40.0);
        assert_eq!(request.diameter_mm, 12.0);
        // The quarter turn about +X takes local y to world z and local z to world -y, so the
        // world point reads back 20 mm along local z and the direction stays local -Y.
        let expected = [60.0, 8.0, -20.0];
        for (got, want) in request.point_mm.iter().zip(expected) {
            assert!((got - want).abs() <= 1e-9, "{got} != {want}");
        }
        for (got, want) in request.direction.iter().zip([0.0, -1.0, 0.0]) {
            assert!((got - want).abs() <= 1e-12, "{got} != {want}");
        }
    }

    #[test]
    fn the_local_line_places_a_rotated_plates_world_point_at_its_local_spot() {
        // The round trip the bench relies on: local -> world by the placement, world -> local
        // by the bench, is the identity.
        let half = core::f64::consts::FRAC_1_SQRT_2;
        let turn = [half, 0.0, 0.0, half];
        let placement = ([40.0, 30.0, 12.0], turn);
        let local_point = [60.0, 8.0, -10.0];
        let local_direction = [0.0, -1.0, 0.0];
        let world_point = {
            let turned = rotate_vector(local_point, turn);
            [turned[0] + 40.0, turned[1] + 30.0, turned[2] + 12.0]
        };
        let world_direction = rotate_vector(local_direction, turn);
        let (point, direction) = local_line(world_point, world_direction, placement.0, placement.1);
        for (got, want) in point.iter().zip(local_point) {
            assert!((got - want).abs() <= 1e-9, "{got} != {want}");
        }
        for (got, want) in direction.iter().zip(local_direction) {
            assert!((got - want).abs() <= 1e-9, "{got} != {want}");
        }
    }

    #[test]
    fn an_incomplete_or_malformed_form_refuses_without_a_command() {
        let refused = |change: &dyn Fn(&mut Panel)| {
            let mut panel = form();
            change(&mut panel);
            pass_request(
                &panel,
                [0.0; 3],
                [0.0, 0.0, 0.0, 1.0],
                PathBuf::from("S"),
                None,
            )
            .err()
            .unwrap_or_else(|| panic!("the form must refuse"))
        };
        assert!(refused(&|p| p.part = None).contains("Pick the bent plate"));
        assert!(refused(&|p| p.part = Some("  ".into())).contains("Pick the bent plate"));
        assert!(refused(&|p| p.part = Some("nope".into())).contains("not a full canonical UUIDv7"));
        assert!(refused(&|p| p.depth = "0".into()).contains("Depth"));
        assert!(refused(&|p| p.depth = "-5".into()).contains("Depth"));
        assert!(refused(&|p| p.depth = "wide".into()).contains("Depth"));
        assert!(refused(&|p| p.diameter = "0".into()).contains("Diameter"));
        assert!(refused(&|p| p.diameter = "wide".into()).contains("Diameter"));
        assert!(refused(&|p| p.point[1] = "wide".into()).contains("Point"));
        assert!(refused(&|p| p.direction[2] = "wide".into()).contains("Direction"));
        assert!(
            refused(&|p| p.direction = ["0".into(), "0".into(), "0".into()]).contains("non-zero")
        );
    }

    #[test]
    fn the_world_direction_is_normalized_in_the_local_frame() {
        // A diagonal world direction arrives at the command unit, whatever its length.
        let mut panel = form();
        panel.direction = ["0".into(), "30".into(), "-30".into()];
        let request = pass_request(
            &panel,
            [0.0; 3],
            [0.0, 0.0, 0.0, 1.0],
            PathBuf::from("S"),
            None,
        )
        .unwrap();
        let squared = request.direction.iter().map(|v| v * v).sum::<f64>();
        assert!((squared - 1.0).abs() <= 1e-12, "{squared}");
    }
}
