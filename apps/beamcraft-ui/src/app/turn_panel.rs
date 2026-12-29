// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Move and Copy by a rotation or a mirror (T03): the modes of the two benches beside the pick of
//! two points. The whole selection turns together, as one revision.

use super::{App, TwoPoint, field, workbench::Bench};
use crate::command;
use crate::edit::{EditKind, Edited};
use beamcraft_commands::transform::SelectionTransform;
use beamcraft_commands::worker::{CopySelection, TransformParts, transform_parts_at};
use beamcraft_engine::work_plane::WorkPlane;
use beamcraft_host::control::Cancellation;
use beamcraft_model::id::ElementId;
use steel::model::command::{ElementMirror, ElementRotate};

/// How the Move and Copy benches place the selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    /// By a displacement between two points.
    #[default]
    Points,
    /// About an axis through a point.
    Rotate,
    /// About a plane that stands on the work plane along a line.
    Mirror,
}

/// The axis of the work plane a rotation turns about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Axis {
    X,
    Y,
    /// Across the work plane.
    #[default]
    Z,
}

/// State of the two modes between frames, as typed: coordinates on the work plane.
#[derive(Debug, Clone)]
pub(crate) struct Panel {
    pub(crate) mode: Mode,
    /// A point on the rotation axis, in millimetres.
    pub(crate) centre: [String; 3],
    pub(crate) axis: Axis,
    /// Rotation angle in degrees.
    pub(crate) angle: String,
    /// The two points of the mirror line, in millimetres.
    pub(crate) line: [[String; 3]; 2],
    /// The work plane the coordinates are on.
    pub(crate) plane: WorkPlane,
}

impl Default for Panel {
    fn default() -> Self {
        let zero = || ["0", "0", "0"].map(String::from);
        Self {
            mode: Mode::Points,
            centre: zero(),
            axis: Axis::Z,
            angle: "90".into(),
            line: [zero(), zero()],
            plane: WorkPlane::default(),
        }
    }
}

fn typed(point: [f64; 3]) -> [String; 3] {
    // A picked point is shown to a thousandth of a millimetre; `+ 0.0` drops a negative zero.
    point.map(|v| ((v * 1000.0).round() / 1000.0 + 0.0).to_string())
}

/// The point as typed on another work plane; what is not a point yet stays as it is.
pub(super) fn retyped(text: &mut [String; 3], from: WorkPlane, to: WorkPlane) {
    if let Ok(local) = point("", text)
        && let Ok(moved) = from.to_world(local).and_then(|world| to.to_local(world))
    {
        *text = typed(moved);
    }
}

/// A typed point of the work plane, in model space.
fn point_on(label: &str, plane: WorkPlane, text: &[String; 3]) -> Result<[f64; 3], String> {
    plane
        .to_world(point(label, text)?)
        .map_err(|error| format!("{label}: {}.", error.message))
}

fn number(label: &str, text: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("{label}: \"{}\" is not a number.", text.trim()))
}

fn point(label: &str, [x, y, z]: &[String; 3]) -> Result<[f64; 3], String> {
    Ok([number(label, x)?, number(label, y)?, number(label, z)?])
}

/// The mirror about the plane through `a` and `b` that stands on a plane with this normal.
fn mirror_along(
    a: [f64; 3],
    b: [f64; 3],
    [nx, ny, nz]: [f64; 3],
) -> Result<SelectionTransform, String> {
    let [dx, dy, dz] = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let normal = [ny * dz - nz * dy, nz * dx - nx * dz, nx * dy - ny * dx];
    if normal.iter().all(|v| v.abs() < 1e-6) {
        return Err("Mirror line: give two points that are apart on the work plane.".into());
    }
    Ok(SelectionTransform::Mirror(ElementMirror {
        point_mm: a,
        normal,
    }))
}

impl Panel {
    /// The transform the form describes.
    fn transform(&self) -> Result<SelectionTransform, String> {
        match self.mode {
            Mode::Points => Err("Pick two points in the view.".into()),
            Mode::Rotate => {
                let degrees = number("Angle", &self.angle)?;
                if degrees.abs() < 1e-6 || degrees.abs() > 360.0 {
                    return Err("Angle: enter an angle up to 360 degrees, not zero.".into());
                }
                Ok(SelectionTransform::Rotate(ElementRotate {
                    pivot_mm: point_on("Centre", self.plane, &self.centre)?,
                    axis: match self.axis {
                        Axis::X => self.plane.x(),
                        Axis::Y => self.plane.y(),
                        Axis::Z => self.plane.normal(),
                    },
                    angle_rad: degrees.to_radians(),
                }))
            }
            Mode::Mirror => {
                let [a, b] = &self.line;
                mirror_along(
                    point_on("First point", self.plane, a)?,
                    point_on("Second point", self.plane, b)?,
                    self.plane.normal(),
                )
            }
        }
    }
}

impl App {
    /// The axes of the work plane: what X, Y and Z mean in the forms and in typed steps. A plan,
    /// an elevation or a section picks on its own plane, but the axes stay those of the work
    /// plane, as in the free 3D view.
    pub(crate) fn work_axes(&self) -> WorkPlane {
        let of_view = self
            .views
            .active_view()
            .is_some_and(|view| self.tools.plane == Some(view.plane));
        match self.views_input {
            Some(free) if of_view => free,
            _ => self.tools.plane,
        }
        .unwrap_or_default()
    }

    /// Keeps the points of the Move, Copy and Array forms where they are in the model when the
    /// work plane changes.
    pub(super) fn sync_work_axes(&mut self) {
        let to = self.work_axes();
        let from = std::mem::replace(&mut self.turn.plane, to);
        if from != to {
            let [a, b] = &mut self.turn.line;
            for text in [&mut self.turn.centre, a, b] {
                retyped(text, from, to);
            }
        }
        let from = std::mem::replace(&mut self.array.plane, to);
        if from != to {
            retyped(&mut self.array.point, from, to);
        }
    }

    /// A picked point as the form shows it.
    fn typed_on_plane(&self, point: [f64; 3]) -> [String; 3] {
        typed(self.turn.plane.to_local(point).unwrap_or(point))
    }

    /// Whether the active bench turns or mirrors the selection.
    pub(super) fn turning(&self) -> bool {
        matches!(self.bench, Bench::Move | Bench::Copy) && self.turn.mode != Mode::Points
    }

    /// Waits for the points of the chosen mode in the view.
    fn arm_turn(&mut self) {
        self.two_point = Some(TwoPoint {
            kind: self.editor.action(),
            from: None,
            endpoint: None,
            points: None,
            turn: self.turn.mode,
        });
        self.edit_note = None;
    }

    /// Takes a point picked for a rotation or a mirror. The centre of a rotation waits for the
    /// angle in the form; the second point of a mirror line runs the command.
    pub(super) fn accept_turn_point(&mut self, armed: TwoPoint, point: [f64; 3]) {
        self.distance_input.clear();
        self.distance_aim = None;
        self.ctrl_reference = None;
        self.sync_work_axes();
        let shown = self.typed_on_plane(point);
        if armed.turn == Mode::Rotate {
            self.turn.centre = shown;
            return;
        }
        let [first, second] = &mut self.turn.line;
        let Some(from) = armed.from else {
            *first = shown;
            self.two_point = Some(TwoPoint {
                from: Some(point),
                ..armed
            });
            return;
        };
        *second = shown;
        // The picked points themselves, not their shown digits.
        match mirror_along(from, point, self.turn.plane.normal()) {
            Ok(transform) => self.spawn_turn(armed.kind, transform),
            Err(message) => self.edit_note = Some(Err(message)),
        }
    }

    /// Runs the rotation or mirror as the form describes it.
    pub(super) fn start_turn(&mut self) {
        self.two_point = None;
        self.sync_work_axes();
        match self.turn.transform() {
            Ok(transform) => self.spawn_turn(self.editor.action(), transform),
            Err(message) => self.edit_note = Some(Err(message)),
        }
    }

    pub(super) fn spawn_turn(&mut self, kind: EditKind, transform: SelectionTransform) {
        if self.other_command_running() {
            self.edit_note = Some(Err("Another command is running; wait for it.".into()));
            return;
        }
        let ids = match self
            .selection_ids()
            .iter()
            .map(|id| ElementId::parse(id))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(ids) if !ids.is_empty() => ids,
            Ok(_) => {
                self.edit_note = Some(Err("Select an element first.".into()));
                return;
            }
            Err(error) => {
                self.edit_note = Some(Err(error.to_string()));
                return;
            }
        };
        if !self.editor.begin_batch() {
            return;
        }
        let (store, actor) = (self.source.store.clone(), self.source.actor.clone());
        self.spawn_edit_task(false, move || {
            let worker = command::model_worker()?;
            if kind == EditKind::Copy {
                return command::commit_copy_selection(
                    &worker,
                    CopySelection {
                        store,
                        actor,
                        sources: ids,
                        transform,
                    },
                );
            }
            let control = command::control_for(Cancellation::default())?;
            let change = transform_parts_at(
                &worker,
                TransformParts {
                    store,
                    actor,
                    ids,
                    transform,
                },
                &control,
            )?;
            Ok(Edited::from_change(EditKind::Move, change))
        });
    }

    /// What the chosen mode waits for, for the status bar.
    pub(super) fn turn_prompt(&self) -> Option<&'static str> {
        match (&self.two_point, self.turn.mode) {
            (Some(two), Mode::Rotate) if two.turn == Mode::Rotate => {
                Some("Pick the centre of rotation. Esc cancels.")
            }
            (Some(two), Mode::Mirror) if two.turn == Mode::Mirror => Some(if two.from.is_some() {
                "Pick the second point of the mirror line. Esc cancels."
            } else {
                "Pick the first point of the mirror line. Esc cancels."
            }),
            (None, Mode::Rotate) => Some("Enter the angle and run the command."),
            _ => None,
        }
    }

    /// The choice of the mode; the picking restarts with it.
    pub(super) fn turn_mode_row(&mut self, ui: &mut egui::Ui) {
        let before = self.turn.mode;
        crate::kit::prop_choice(
            ui,
            "turn-method",
            "Method",
            &mut self.turn.mode,
            &[
                (Mode::Points, "By two points"),
                (Mode::Rotate, "Rotate"),
                (Mode::Mirror, "Mirror"),
            ],
        );
        if self.turn.mode != before {
            self.two_point = None;
            if self.turn.mode == Mode::Points {
                self.arm_two_point(self.editor.action());
            } else {
                self.arm_turn();
            }
        }
    }

    /// The fields of a rotation or a mirror.
    pub(super) fn turn_fields(&mut self, ui: &mut egui::Ui) {
        self.sync_work_axes();
        let pick = match self.turn.mode {
            Mode::Points => return,
            Mode::Rotate => {
                for (label, value) in ["Centre X, mm", "Centre Y, mm", "Centre Z, mm"]
                    .into_iter()
                    .zip(&mut self.turn.centre)
                {
                    field(ui, label, value);
                }
                crate::kit::prop_choice(
                    ui,
                    "turn-axis",
                    "Work plane axis",
                    &mut self.turn.axis,
                    &[(Axis::X, "X"), (Axis::Y, "Y"), (Axis::Z, "Z")],
                );
                field(ui, "Angle, °", &mut self.turn.angle);
                "Pick centre"
            }
            Mode::Mirror => {
                let labels = [
                    ["Point 1 X, mm", "Point 1 Y, mm", "Point 1 Z, mm"],
                    ["Point 2 X, mm", "Point 2 Y, mm", "Point 2 Z, mm"],
                ];
                for (labels, point) in labels.into_iter().zip(&mut self.turn.line) {
                    for (label, value) in labels.into_iter().zip(point) {
                        field(ui, label, value);
                    }
                }
                "Pick mirror line"
            }
        };
        if ui
            .add_enabled(self.two_point.is_none(), egui::Button::new(pick))
            .clicked()
        {
            self.arm_turn();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_form_describes_a_rotation_and_a_mirror() {
        let up = [0.0, 0.0, 1.0];
        let mut panel = Panel {
            mode: Mode::Rotate,
            centre: ["100", "0", "0"].map(String::from),
            ..Panel::default()
        };
        assert_eq!(
            panel.transform().unwrap(),
            SelectionTransform::Rotate(ElementRotate {
                pivot_mm: [100.0, 0.0, 0.0],
                axis: up,
                angle_rad: core::f64::consts::FRAC_PI_2,
            })
        );
        for wrong in ["0", "x", "720"] {
            panel.angle = wrong.into();
            assert!(panel.transform().unwrap_err().starts_with("Angle"));
        }
        panel.mode = Mode::Mirror;
        assert!(panel.transform().is_err(), "the two points coincide");
        // A line along Y on the ground mirrors X.
        panel.line = [["500", "0", "0"], ["500", "1000", "0"]].map(|p| p.map(String::from));
        let mirrored = panel.transform().unwrap().point([600.0, 7.0, 3.0]);
        let mirrored = mirrored.unwrap();
        assert!((mirrored[0] - 400.0).abs() < 1e-9 && mirrored[1..] == [7.0, 3.0]);
    }
    #[test]
    fn the_form_follows_the_work_plane() {
        // X of the plane runs along model Y, its normal along model X.
        let plane = WorkPlane::parallel("yz", 100.0).unwrap();
        let mut panel = Panel {
            mode: Mode::Rotate,
            centre: ["10", "20", "0"].map(String::from),
            plane,
            ..Panel::default()
        };
        let SelectionTransform::Rotate(turn) = panel.transform().unwrap() else {
            panic!("a rotation");
        };
        assert_eq!(turn.pivot_mm, [100.0, 10.0, 20.0]);
        assert_eq!(turn.axis, [1.0, 0.0, 0.0], "Z of the plane");
        panel.axis = Axis::X;
        let SelectionTransform::Rotate(turn) = panel.transform().unwrap() else {
            panic!("a rotation");
        };
        assert_eq!(turn.axis, [0.0, 1.0, 0.0]);
        // Another plane shows the same model point by its own coordinates.
        retyped(&mut panel.centre, plane, WorkPlane::default());
        assert_eq!(panel.centre, ["100", "10", "20"]);
    }

    #[test]
    fn an_elevation_keeps_the_axes_of_the_work_plane() {
        use beamcraft_engine::views::ModelView;
        use beamcraft_model::id::Uuid7;
        let Some(mut app) = crate::app::tests::headless() else {
            return;
        };
        let id = Uuid7::parse("019a7bf0-0000-7000-8000-000000000021").unwrap();
        let elevation = WorkPlane::parallel("xz", 1200.0).unwrap();
        app.views
            .book
            .insert(ModelView::new(id, "Elevation", elevation, 5000.0))
            .unwrap();
        app.open_pane(Some(id));
        assert_eq!(app.tools.plane, Some(elevation), "picking is on the view");
        assert_eq!(app.work_axes(), WorkPlane::default());
        // A plane the user sets while the view is open is the work plane.
        let chosen = WorkPlane::parallel("yz", 300.0).unwrap();
        app.install_plane(Some(chosen));
        assert_eq!(app.work_axes(), chosen);
        app.turn.centre = ["5", "6", "7"].map(String::from);
        app.array.point = ["5", "6", "7"].map(String::from);
        app.turn.plane = WorkPlane::default();
        app.array.plane = WorkPlane::default();
        app.sync_work_axes();
        assert_eq!(app.turn.centre, ["6", "7", "-295"]);
        assert_eq!(app.array.point, app.turn.centre);
    }
}
