// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Linear and polar arrays of the selected part.

use super::App;
use crate::command;
use crate::tools::{MAX_TEXT, ToolError};
use beamcraft_commands::array::array_distances;
use beamcraft_commands::worker::{ArrayParts, array_parts_at};
use beamcraft_host::control::Cancellation;
use beamcraft_model::id::ElementId;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use steel::model::command::ArrayStep;

/// Which array pattern the form builds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ArrayKind {
    /// Copies along a direction vector at listed distances.
    #[default]
    Linear,
    /// Copies rotated around an axis at equal angular step.
    Polar,
}

impl ArrayKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear array",
            Self::Polar => "Polar array",
        }
    }
}

/// State of the Array bench between frames.
pub(crate) struct Panel {
    /// Linear or Polar array.
    pub(crate) kind: ArrayKind,
    /// Number of copies of a polar array.
    pub(crate) count: String,
    /// Optional base label.
    pub(crate) name: String,
    /// Linear direction vector `[X, Y, Z]` on the work plane.
    pub(crate) direction: [String; 3],
    /// Distances between the linear copies in mm, as on a grid: `2*5000 3000`.
    pub(crate) distances: String,
    /// Polar centre point `[X, Y, Z]` on the work plane, in mm.
    pub(crate) point: [String; 3],
    /// Polar rotation axis `[X, Y, Z]` on the work plane.
    pub(crate) axis: [String; 3],
    /// Polar step angle in display degrees.
    pub(crate) angle_deg: String,
    /// The work plane whose axes the directions and the centre follow.
    pub(crate) plane: beamcraft_engine::work_plane::WorkPlane,
    /// Operation identity of the array the window is trying to commit. It survives an
    /// uncertain outcome, so resubmitting the form resolves the committed operation instead of
    /// writing a second array; any resolved outcome or Cancel clears it.
    pub(crate) pending_op: Option<String>,
    pub(super) commit_job: Option<Receiver<Result<String, ToolError>>>,
    /// Last outcome or refusal message.
    pub(crate) note: Option<Result<String, String>>,
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self {
            kind: ArrayKind::default(),
            count: "3".into(),
            name: String::new(),
            direction: ["1".into(), "0".into(), "0".into()],
            distances: "3*3000".into(),
            point: ["0".into(), "0".into(), "0".into()],
            axis: ["0".into(), "0".into(), "1".into()],
            angle_deg: "45".into(),
            plane: Default::default(),
            pending_op: None,
            commit_job: None,
            note: None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.commit_job.is_some()
    }
}

fn triple(label: &str, coords: &[String; 3]) -> Result<[f64; 3], String> {
    let mut values = [0.0; 3];
    for (slot, input) in values.iter_mut().zip(coords) {
        let value = input.trim();
        *slot = value
            .parse::<f64>()
            .map_err(|_| format!("{label}: \"{value}\" is not a valid number."))?;
        if !slot.is_finite() {
            return Err(format!("{label}: enter finite numbers."));
        }
    }
    Ok(values)
}

impl Panel {
    fn prepare(
        &self,
        store: &Path,
        actor: Option<&str>,
        source: &str,
    ) -> Result<ArrayParts, String> {
        if source.trim().is_empty() {
            return Err("Select an element in the view to array.".into());
        }
        let source = ElementId::parse(source.trim()).map_err(|error| error.to_string())?;
        let (count, step) = match self.kind {
            ArrayKind::Linear => {
                let direction = self
                    .plane
                    .vector_to_world(triple("Direction", &self.direction)?);
                let distances_mm = array_distances(&self.distances)
                    .map_err(|error| format!("Distances: {}.", error.message))?;
                (
                    distances_mm.len(),
                    ArrayStep::Linear {
                        direction,
                        distances_mm,
                    },
                )
            }
            ArrayKind::Polar => {
                let count = self
                    .count
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| "Count: enter a positive integer.".to_owned())?;
                if count == 0 {
                    return Err("Count: must be at least 1.".into());
                }
                let point_mm = self
                    .plane
                    .to_world(triple("Point", &self.point)?)
                    .map_err(|error| format!("Point: {}.", error.message))?;
                let axis = self.plane.vector_to_world(triple("Axis", &self.axis)?);
                let degrees = self
                    .angle_deg
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| "Angle: enter a number of degrees.".to_owned())?;
                if !degrees.is_finite() || degrees.abs() < 1e-6 {
                    return Err("Angle: enter a non-zero angle in degrees.".into());
                }
                (
                    count as usize,
                    ArrayStep::Polar {
                        point_mm,
                        axis,
                        angle_rad: degrees.to_radians(),
                    },
                )
            }
        };
        let name = self.name.trim();
        if name.len() > MAX_TEXT {
            return Err(format!("Name: at most {MAX_TEXT} bytes."));
        }
        Ok(ArrayParts {
            store: store.to_owned(),
            actor: actor.map(str::to_owned),
            source,
            count,
            name: (!name.is_empty()).then(|| name.to_owned()),
            step,
            op: None,
        })
    }
}

impl App {
    /// Starts the configured linear or polar array command on a worker thread.
    pub(crate) fn start_array_commit(&mut self) {
        if self.other_command_running() || self.array.busy() {
            self.array.note = Some(Err("Another command is running; wait for it.".into()));
            return;
        }
        self.sync_work_axes();
        let id = self.editor.selected().map_or("", |info| info.id.as_str());
        let mut request =
            match self
                .array
                .prepare(&self.source.store, self.source.actor.as_deref(), id)
            {
                Ok(request) => request,
                Err(message) => {
                    self.array.note = Some(Err(message));
                    return;
                }
            };
        let op = match self.array.pending_op.clone() {
            Some(op) => op,
            None => match beamcraft_commands::project::creation::fresh_id() {
                Ok(id) => id.to_string(),
                Err(error) => {
                    self.array.note = Some(Err(error.message.to_owned()));
                    return;
                }
            },
        };
        self.array.pending_op = Some(op.clone());
        request.op = Some(op);
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-array-cmd".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    let count = array_parts_at(&worker, request, &control)?;
                    Ok(format!("Array created ({count} copies)."))
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.array.commit_job = Some(rx);
                self.array.note = None;
            }
            Err(_) => {
                self.array.note = Some(Err("The array command could not be started.".into()));
            }
        }
    }

    /// Polls any running array command.
    pub(crate) fn poll_array(&mut self) {
        let Some(rx) = &self.array.commit_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(res) => res,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The array edit ended without a result.",
            )),
        };
        self.array.commit_job = None;
        match result {
            Ok(msg) => {
                self.array.pending_op = None;
                self.array.note = Some(Ok(msg));
                self.reload();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    // The operation identity stays pending: resubmitting the same array
                    // resolves the committed operation instead of writing a second one.
                    self.reload();
                } else {
                    self.array.pending_op = None;
                }
                self.array.note = Some(Err(error.to_string()));
            }
        }
    }

    /// Bottom action bar for `Bench::Array`.
    pub(crate) fn array_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.array.busy() || self.other_command_running();
        let has_sel = self.editor.selected().is_some();
        let done = crate::kit::actions(ui, "Create array", !busy && has_sel, "Cancel", busy);
        if done.primary {
            self.start_array_commit();
        }
        if done.cancel {
            self.array.pending_op = None;
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// Renders the Array inspector panel (`Bench::Array`).
    pub(crate) fn array_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        use crate::theme::Icon;
        self.sync_work_axes();
        ui.set_max_width(ui.available_width());
        kit::type_box(ui, Icon::Array, "Array copies");
        let selected_label = self
            .editor
            .selected()
            .map(|info| format!("{} {}", info.kind, info.name));

        kit::section(ui, "array", "Pattern", true, |ui| {
            kit::prop_info(ui, "Source part", selected_label.as_deref(), "—");
            kit::prop_row(ui, "Mode", |ui| {
                egui::ComboBox::from_id_salt("array-mode")
                    .width((ui.available_width() - kit::FIT).max(80.0))
                    .selected_text(self.array.kind.label())
                    .show_ui(ui, |ui| {
                        for k in [ArrayKind::Linear, ArrayKind::Polar] {
                            ui.selectable_value(&mut self.array.kind, k, k.label());
                        }
                    });
            });
            if self.array.kind == ArrayKind::Polar {
                super::field(ui, "Copies count", &mut self.array.count);
            }
            super::field(ui, "Name prefix", &mut self.array.name);
        });

        kit::section(ui, "array", "Geometry", true, |ui| match self.array.kind {
            ArrayKind::Linear => {
                for (label, val) in ["Direction X", "Direction Y", "Direction Z"]
                    .into_iter()
                    .zip(&mut self.array.direction)
                {
                    super::field(ui, label, val);
                }
                super::field(ui, "Distances, mm", &mut self.array.distances);
            }
            ArrayKind::Polar => {
                for (label, val) in ["Center X, mm", "Center Y, mm", "Center Z, mm"]
                    .into_iter()
                    .zip(&mut self.array.point)
                {
                    super::field(ui, label, val);
                }
                for (label, val) in ["Axis X", "Axis Y", "Axis Z"]
                    .into_iter()
                    .zip(&mut self.array.axis)
                {
                    super::field(ui, label, val);
                }
                super::field(ui, "Step angle, °", &mut self.array.angle_deg);
            }
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const ID: &str = "019a7bf0-0000-7000-8000-000000000001";

    #[test]
    fn both_array_patterns_prepare_typed_steps() {
        let mut panel = Panel::empty();
        panel.name = " Bay ".into();
        panel.distances = "2*6000 4500".into();
        let linear = panel.prepare(Path::new("m"), Some(ID), ID).unwrap();
        assert_eq!(linear.count, 3);
        assert_eq!(linear.actor.as_deref(), Some(ID));
        assert_eq!(linear.name.as_deref(), Some("Bay"));
        assert_eq!(
            linear.step,
            ArrayStep::Linear {
                direction: [1.0, 0.0, 0.0],
                distances_mm: vec![6000.0, 6000.0, 4500.0]
            }
        );
        panel.distances = "2x6000".into();
        let refused = panel.prepare(Path::new("m"), None, ID).unwrap_err();
        assert!(refused.contains("2*5000 3000"), "{refused}");
        panel.kind = ArrayKind::Polar;
        panel.angle_deg = "60".into();
        let polar = panel.prepare(Path::new("m"), None, ID).unwrap();
        assert_eq!(
            polar.step,
            ArrayStep::Polar {
                point_mm: [0.0; 3],
                axis: [0.0, 0.0, 1.0],
                angle_rad: 60.0_f64.to_radians()
            }
        );
    }
    #[test]
    fn an_array_runs_along_the_work_plane_axes() {
        let mut panel = Panel::empty();
        // X of the plane runs along model Y, its normal along model X.
        panel.plane = beamcraft_engine::work_plane::WorkPlane::parallel("yz", 100.0).unwrap();
        let linear = panel.prepare(Path::new("m"), None, ID).unwrap();
        assert!(matches!(
            linear.step,
            ArrayStep::Linear { direction, .. } if direction == [0.0, 1.0, 0.0]
        ));
        panel.kind = ArrayKind::Polar;
        let polar = panel.prepare(Path::new("m"), None, ID).unwrap();
        assert!(matches!(
            polar.step,
            ArrayStep::Polar { point_mm, axis, .. }
                if point_mm == [100.0, 0.0, 0.0] && axis == [1.0, 0.0, 0.0]
        ));
    }
}
