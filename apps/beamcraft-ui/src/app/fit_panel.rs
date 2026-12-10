// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Part fittings, cuts, splits and holes (#851):
//! - `Bench::Fit`: trim a part's end flush with a plate (`fit-end-to-part`, A13).
//! - `Bench::Cut`: cut a part by another part (`cut-by-part`), cut by a plane (`cut-by-plane`),
//!   split a part (`split-part`) or combine two parts (`combine-parts`).
//! - `Bench::Hole`: create a round or rectangular through-hole (`add-hole`) or remove one
//!   (`remove-hole`).

use super::App;
use crate::command;
use crate::edit::{Ray, pick_point_in};
use crate::tools::ToolError;
use beamcraft_commands::worker::{
    CuttingPlane, FabricatePart, FabricationEdit, HoleInput, PartFabrication, fabricate_part_at,
};
use beamcraft_host::control::Cancellation;
use beamcraft_model::id::{ElementId, OpId};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use steel::model::command::KeepSide;

/// Sub-mode of the Cut bench (`Bench::Cut`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CutMode {
    /// `cut-by-part`: boolean cut by a tool part.
    #[default]
    ByPart,
    /// `cut-by-plane`: half-space plane cut.
    ByPlane,
    /// `split-part`: split one part across a plane into two parts.
    Split,
    /// `combine-parts`: merge two colinear/coplanar parts into one.
    Combine,
}

impl CutMode {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::ByPart => "Cut by part",
            Self::ByPlane => "Cut by plane",
            Self::Split => "Split part",
            Self::Combine => "Combine parts",
        }
    }
}

/// Sub-mode of the Hole bench (`Bench::Hole`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum HoleKind {
    /// Round hole along a 3D axis (`--axis-point`, `--axis-direction`, `--diameter`).
    #[default]
    AxisRound,
    /// Plate-local round hole (`--hole-round X,Y,D`).
    PlateRound,
    /// Plate-local rectangular hole (`--hole-rect X,Y,W,H`).
    PlateRect,
}

impl HoleKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::AxisRound => "Round hole (3D pick)",
            Self::PlateRound => "Plate round (local X, Y)",
            Self::PlateRect => "Plate rect (local X, Y, W, H)",
        }
    }
}

/// The Fit, Cut and Hole benches' state between frames.
pub(crate) struct Panel {
    /// The part to trim, cut or drill: a beam, a column or a plate.
    pub(crate) part: Option<String>,
    /// The tool part (`fit-end-to-part`, `cut-by-part`, `combine-parts`).
    pub(crate) tool: Option<String>,
    /// Sub-mode when on `Bench::Cut`.
    pub(crate) cut_mode: CutMode,
    /// Plane point `[X, Y, Z]` in mm for `cut-by-plane` / `split-part`, or 3D hole point.
    pub(crate) point: [String; 3],
    /// Plane normal or hole axis direction `[X, Y, Z]`.
    pub(crate) normal: [String; 3],
    /// `--keep` for `cut-by-plane` and `split-part`: `positive` or `negative`.
    pub(crate) keep: String,
    /// `--new-name` for `split-part`.
    pub(crate) split_name: String,
    /// Sub-mode when on `Bench::Hole`.
    pub(crate) hole_kind: HoleKind,
    /// Local `[X, Y]` in mm for plate holes.
    pub(crate) local_xy: [String; 2],
    /// Hole diameter in mm.
    pub(crate) diameter: String,
    /// Rectangular hole `[W, H]` in mm.
    pub(crate) rect_wh: [String; 2],
    /// Operation ID for `remove-hole` or `remove-cut`.
    pub(crate) remove_op_id: String,
    pub(super) commit_job: Option<Receiver<Result<String, ToolError>>>,
    /// The last outcome, shown in the status bar.
    pub(crate) note: Option<Result<String, String>>,
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self {
            part: None,
            tool: None,
            cut_mode: CutMode::default(),
            point: ["0".into(), "0".into(), "0".into()],
            normal: ["0".into(), "0".into(), "1".into()],
            keep: "positive".into(),
            split_name: "Split part".into(),
            hole_kind: HoleKind::default(),
            local_xy: ["100".into(), "100".into()],
            diameter: "22".into(),
            rect_wh: ["60".into(), "40".into()],
            remove_op_id: String::new(),
            commit_job: None,
            note: None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.commit_job.is_some()
    }

    /// Forgets the picked pair.
    pub(super) fn clear_placement(&mut self) {
        self.part = None;
        self.tool = None;
    }
}

fn triple(label: &str, coords: &[String; 3]) -> Result<[f64; 3], String> {
    let mut out = [0.0f64; 3];
    for (slot, s) in out.iter_mut().zip(coords) {
        let t = s.trim();
        let v = t
            .parse::<f64>()
            .map_err(|_| format!("{label}: \"{t}\" is not a valid number."))?;
        if !v.is_finite() {
            return Err(format!("{label}: enter finite numbers."));
        }
        *slot = v;
    }
    Ok(out)
}

fn positive_num(label: &str, text: &str) -> Result<f64, String> {
    let t = text.trim();
    let v = t
        .parse::<f64>()
        .map_err(|_| format!("{label}: \"{t}\" is not a valid number."))?;
    if !v.is_finite() || v <= 0.0 {
        return Err(format!("{label}: enter a positive number of millimetres."));
    }
    Ok(v)
}

impl Panel {
    fn target(&self, missing: &str) -> Result<ElementId, String> {
        let id = self
            .part
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| missing.to_owned())?;
        ElementId::parse(id).map_err(|error| error.to_string())
    }

    fn with_tool(
        &self,
        missing: &str,
        same: &str,
        operation: impl FnOnce(ElementId) -> PartFabrication,
    ) -> Result<(ElementId, FabricationEdit), String> {
        let target = self.target(missing)?;
        let tool = self
            .tool
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| missing.to_owned())?;
        let tool = ElementId::parse(tool).map_err(|error| error.to_string())?;
        if target == tool {
            return Err(same.to_owned());
        }
        Ok((target, FabricationEdit::Part(operation(tool))))
    }

    fn cutting_plane(&self) -> Result<CuttingPlane, String> {
        Ok(CuttingPlane {
            point_mm: triple("Point", &self.point)?,
            normal: triple("Normal", &self.normal)?,
            keep: if self.keep.trim() == "negative" {
                KeepSide::Negative
            } else {
                KeepSide::Positive
            },
        })
    }

    fn make_hole(&self) -> Result<(ElementId, FabricationEdit), String> {
        let target = self.target("Pick the part to drill in the view.")?;
        let local = || -> Result<[f64; 2], String> {
            let [lx, ly] = &self.local_xy;
            let number = |label: &str, text: &str| {
                text.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| format!("{label}: enter a number."))
            };
            Ok([number("Local X", lx)?, number("Local Y", ly)?])
        };
        let input = match self.hole_kind {
            HoleKind::AxisRound => HoleInput::MemberRound {
                point_mm: triple("Hole point", &self.point)?,
                direction: triple("Axis direction", &self.normal)?,
                diameter_mm: positive_num("Diameter", &self.diameter)?,
            },
            HoleKind::PlateRound => HoleInput::PlateRound {
                centre_mm: local()?,
                diameter_mm: positive_num("Diameter", &self.diameter)?,
            },
            HoleKind::PlateRect => {
                let [width, height] = &self.rect_wh;
                HoleInput::PlateRectangle {
                    corner_mm: local()?,
                    dimensions_mm: [
                        positive_num("Width", width)?,
                        positive_num("Height", height)?,
                    ],
                }
            }
        };
        Ok((target, FabricationEdit::AddHole(input)))
    }

    fn remove_hole(&self) -> Result<(ElementId, FabricationEdit), String> {
        let target = self.target("Pick the part with the hole to remove.")?;
        let operation = OpId::parse(self.remove_op_id.trim()).map_err(|error| error.to_string())?;
        Ok((target, FabricationEdit::RemoveHole(operation)))
    }
}

impl App {
    /// The first click picks the part to trim, the second the plate. Only what the active view
    /// shows can be picked, and the selection switches apply, as they do to selection.
    pub(crate) fn fit_click(&mut self, ray: Ray) {
        if self.other_command_running() || self.fit.busy() {
            return;
        }
        let Some(loaded) = &self.loaded else {
            return;
        };
        let picked = match self.views.active_view() {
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
            None => pick_point_in(&loaded.snapshot, &ray).map(|opt| opt.map(|(pt, id)| (id, pt))),
        };
        match picked {
            Ok(Some((id, pt))) => {
                let snapped_pt = self.creation_point(ray, false).unwrap_or(pt);
                if self.bench == super::workbench::Bench::Hole {
                    self.fit.part = Some(id);
                    self.fit.point = snapped_pt.map(|v| format!("{:.1}", v));
                    self.fit.note = Some(Ok(
                        "Part and hole point picked. Adjust parameters and click Create hole."
                            .into(),
                    ));
                    return;
                }
                if self.bench == super::workbench::Bench::Cut
                    && matches!(self.fit.cut_mode, CutMode::ByPlane | CutMode::Split)
                {
                    self.fit.part = Some(id);
                    self.fit.point = snapped_pt.map(|v| format!("{:.1}", v));
                    self.fit.note = Some(Ok(
                        "Part and plane point picked. Set normal and click Apply.".into(),
                    ));
                    return;
                }
                if self.fit.part.as_deref() == Some(id.as_str()) {
                    self.fit.note =
                        Some(Err("That is the first part; pick the second part.".into()));
                    return;
                }
                if self.fit.part.is_none() {
                    self.fit.part = Some(id);
                } else {
                    self.fit.tool = Some(id);
                    if self.bench == super::workbench::Bench::Fit {
                        self.start_fit_commit();
                    } else if self.bench == super::workbench::Bench::Cut {
                        self.start_cut_commit();
                    }
                    return;
                }
                self.fit.note = None;
            }
            Ok(None) => self.fit.note = Some(Err("No part was hit; aim at a model face.".into())),
            Err(error) => self.fit.note = Some(Err(error.to_string())),
        }
    }

    fn run_fit_job(
        &mut self,
        prepared: Result<(ElementId, FabricationEdit), String>,
        ok_message: &'static str,
    ) {
        if self.other_command_running() {
            self.fit.note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        let (target, edit) = match prepared {
            Ok(values) => values,
            Err(message) => {
                self.fit.note = Some(Err(message));
                return;
            }
        };
        let request = FabricatePart {
            store: self.source.store.clone(),
            actor: self.source.actor.clone(),
            target,
            edit,
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-fit-cut-hole".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    fabricate_part_at(&worker, request, &control)?;
                    Ok(ok_message.to_owned())
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.fit.commit_job = Some(rx);
                self.fit.note = None;
            }
            Err(_) => self.fit.note = Some(Err("The command could not be started.".into())),
        }
    }

    /// Fits the selected part to the picked plate.
    pub(crate) fn start_fit_commit(&mut self) {
        let request = self.fit.with_tool(
            "Pick the part to trim, then the plate it fits to.",
            "A part cannot be fitted to itself; pick the plate.",
            PartFabrication::Fit,
        );
        self.run_fit_job(
            request,
            "End fitted. Pick the next part, or press Esc to finish.",
        );
    }

    /// Starts the active operation on the Cut bench.
    pub(crate) fn start_cut_commit(&mut self) {
        let fit = &self.fit;
        let (request, message) = match fit.cut_mode {
            CutMode::ByPart => (
                fit.with_tool(
                    "Pick the part to cut, then the cutting part.",
                    "A part cannot cut itself; pick a different cutting part.",
                    PartFabrication::Cut,
                ),
                "Part cut applied.",
            ),
            CutMode::ByPlane => (
                (|| {
                    Ok((
                        fit.target("Pick the part to cut in the view.")?,
                        FabricationEdit::CutPlane(fit.cutting_plane()?),
                    ))
                })(),
                "Plane cut applied.",
            ),
            CutMode::Split => (
                (|| {
                    let target = fit.target("Pick the part to split in the view.")?;
                    let name = fit.split_name.trim();
                    if name.is_empty() {
                        return Err("New name: enter a name for the second part.".into());
                    }
                    Ok((
                        target,
                        FabricationEdit::Part(PartFabrication::Split {
                            name: name.to_owned(),
                            plane: fit.cutting_plane()?,
                        }),
                    ))
                })(),
                "Part split into two parts.",
            ),
            CutMode::Combine => (
                fit.with_tool(
                    "Pick the main (survivor) part, then the part to combine into it.",
                    "Pick two distinct parts to combine.",
                    PartFabrication::Combine,
                ),
                "Parts combined.",
            ),
        };
        self.run_fit_job(request, message);
    }

    /// Adds the hole configured on the Hole bench.
    pub(crate) fn start_hole_commit(&mut self) {
        self.run_fit_job(self.fit.make_hole(), "Hole created.");
    }

    /// Drains the fit/cut/hole commit; a success reloads the model and readies the next pair.
    pub(crate) fn poll_fit(&mut self) {
        let Some(rx) = &self.fit.commit_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The edit ended without a result.",
            )),
        };
        self.fit.commit_job = None;
        if self.bench == super::workbench::Bench::Fit
            || (self.bench == super::workbench::Bench::Cut
                && matches!(self.fit.cut_mode, CutMode::ByPart | CutMode::Combine))
        {
            self.fit.clear_placement();
        }
        match result {
            Ok(msg) => {
                self.fit.note = Some(Ok(msg));
                self.reload();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.reload();
                }
                self.fit.note = Some(Err(error.to_string()));
            }
        }
    }

    /// Bottom action bar for `Bench::Fit`.
    pub(crate) fn fit_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.fit.busy() || self.other_command_running();
        let can_apply = !busy && self.fit.part.is_some() && self.fit.tool.is_some();
        let done = crate::kit::actions(ui, "Fit end", can_apply, "Cancel", busy);
        if done.primary {
            self.start_fit_commit();
        }
        if done.cancel {
            self.fit.clear_placement();
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// Bottom action bar for `Bench::Cut`.
    pub(crate) fn cut_part_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.fit.busy() || self.other_command_running();
        let primary = match self.fit.cut_mode {
            CutMode::ByPart | CutMode::ByPlane => "Apply cut",
            CutMode::Split => "Split part",
            CutMode::Combine => "Combine",
        };
        let can_apply = !busy && self.fit.part.is_some();
        let done = crate::kit::actions(ui, primary, can_apply, "Cancel", busy);
        if done.primary {
            self.start_cut_commit();
        }
        if done.cancel {
            self.fit.clear_placement();
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// Bottom action bar for `Bench::Hole`.
    pub(crate) fn hole_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.fit.busy() || self.other_command_running();
        let can_apply = !busy && self.fit.part.is_some();
        let done = crate::kit::actions(ui, "Create hole", can_apply, "Cancel", busy);
        if done.primary {
            self.start_hole_commit();
        }
        if done.cancel {
            self.fit.clear_placement();
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// The inspector panel of the Fit end bench (`Bench::Fit`).
    pub(crate) fn fit_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        let palette = crate::theme::Palette::current(ui);
        ui.set_max_width(ui.available_width());
        kit::type_box(ui, crate::theme::Icon::End, "Fit end to part");
        kit::section(ui, "fit", "Parts", true, |ui| {
            kit::prop_info(ui, "Part to trim", self.fit.part.as_deref(), "Click a part");
            kit::prop_info(
                ui,
                "Fit to plate",
                self.fit.tool.as_deref(),
                "Click a plate",
            );
            kit::prop_row(ui, "", |ui| {
                ui.label(
                    egui::RichText::new(if self.fit.part.is_none() {
                        "Click the beam, column or plate whose end is trimmed."
                    } else {
                        "Click the plate the end fits to; the end nearer the plate is trimmed \
                         flush with its nearest face."
                    })
                    .size(11.0)
                    .color(palette.muted),
                );
            });
            kit::prop_row(ui, "", |ui| {
                if ui
                    .add_enabled(
                        self.fit.part.is_some() && !self.fit.busy(),
                        egui::Button::new("Clear picks"),
                    )
                    .clicked()
                {
                    self.fit.clear_placement();
                }
            });
        });
    }

    /// The inspector panel of the Cut & Split bench (`Bench::Cut`).
    pub(crate) fn cut_part_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        use crate::theme::Icon;
        ui.set_max_width(ui.available_width());
        kit::type_box(ui, Icon::Cut, "Cut & split part");
        if self.fit.part.is_none()
            && let Some(sel) = self.editor.selected()
        {
            self.fit.part = Some(sel.id.clone());
        }
        kit::section(ui, "cut-part", "Operation", true, |ui| {
            kit::prop_row(ui, "Mode", |ui| {
                egui::ComboBox::from_id_salt("cut-part-mode")
                    .width((ui.available_width() - kit::FIT).max(80.0))
                    .selected_text(self.fit.cut_mode.label())
                    .show_ui(ui, |ui| {
                        for mode in [
                            CutMode::ByPart,
                            CutMode::ByPlane,
                            CutMode::Split,
                            CutMode::Combine,
                        ] {
                            ui.selectable_value(&mut self.fit.cut_mode, mode, mode.label());
                        }
                    });
            });
            kit::prop_info(
                ui,
                if self.fit.cut_mode == CutMode::Combine {
                    "Survivor part"
                } else {
                    "Target part"
                },
                self.fit.part.as_deref(),
                "Click a part in view",
            );
            match self.fit.cut_mode {
                CutMode::ByPart | CutMode::Combine => {
                    kit::prop_info(
                        ui,
                        if self.fit.cut_mode == CutMode::Combine {
                            "Part to merge"
                        } else {
                            "Cutting part"
                        },
                        self.fit.tool.as_deref(),
                        "Click second part",
                    );
                }
                CutMode::ByPlane | CutMode::Split => {
                    if self.fit.cut_mode == CutMode::Split {
                        super::field(ui, "New part name", &mut self.fit.split_name);
                    }
                    for (label, val) in ["Point X, mm", "Point Y, mm", "Point Z, mm"]
                        .into_iter()
                        .zip(&mut self.fit.point)
                    {
                        super::field(ui, label, val);
                    }
                    for (label, val) in ["Normal X", "Normal Y", "Normal Z"]
                        .into_iter()
                        .zip(&mut self.fit.normal)
                    {
                        super::field(ui, label, val);
                    }
                    super::creation_panel::token_combo(
                        ui,
                        "cut-keep-side",
                        "Keep side",
                        &mut self.fit.keep,
                        &[("positive", "Positive"), ("negative", "Negative")],
                    );
                }
            }
        });
    }

    /// The inspector panel of the Hole bench (`Bench::Hole`).
    pub(crate) fn hole_panel(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        use crate::theme::{self, Icon, Kind};
        ui.set_max_width(ui.available_width());
        kit::type_box(ui, Icon::Hole, "Bolt / part holes");
        let busy = self.fit.busy() || self.other_command_running();
        if self.fit.part.is_none()
            && let Some(sel) = self.editor.selected()
        {
            self.fit.part = Some(sel.id.clone());
        }
        kit::section(ui, "hole", "Create hole", true, |ui| {
            kit::prop_info(
                ui,
                "Target part",
                self.fit.part.as_deref(),
                "Click a part in view",
            );
            kit::prop_row(ui, "Shape", |ui| {
                egui::ComboBox::from_id_salt("hole-shape-kind")
                    .width((ui.available_width() - kit::FIT).max(80.0))
                    .selected_text(self.fit.hole_kind.label())
                    .show_ui(ui, |ui| {
                        for kind in [
                            HoleKind::AxisRound,
                            HoleKind::PlateRound,
                            HoleKind::PlateRect,
                        ] {
                            ui.selectable_value(&mut self.fit.hole_kind, kind, kind.label());
                        }
                    });
            });
            match self.fit.hole_kind {
                HoleKind::AxisRound => {
                    for (label, val) in ["Point X, mm", "Point Y, mm", "Point Z, mm"]
                        .into_iter()
                        .zip(&mut self.fit.point)
                    {
                        super::field(ui, label, val);
                    }
                    for (label, val) in ["Axis X", "Axis Y", "Axis Z"]
                        .into_iter()
                        .zip(&mut self.fit.normal)
                    {
                        super::field(ui, label, val);
                    }
                    super::field(ui, "Diameter, mm", &mut self.fit.diameter);
                }
                HoleKind::PlateRound => {
                    let [lx, ly] = &mut self.fit.local_xy;
                    super::field(ui, "Local X, mm", lx);
                    super::field(ui, "Local Y, mm", ly);
                    super::field(ui, "Diameter, mm", &mut self.fit.diameter);
                }
                HoleKind::PlateRect => {
                    let [lx, ly] = &mut self.fit.local_xy;
                    let [rw, rh] = &mut self.fit.rect_wh;
                    super::field(ui, "Local X, mm", lx);
                    super::field(ui, "Local Y, mm", ly);
                    super::field(ui, "Width, mm", rw);
                    super::field(ui, "Height, mm", rh);
                }
            }
        });

        kit::section(ui, "hole", "Remove hole", false, |ui| {
            super::field(ui, "Operation ID", &mut self.fit.remove_op_id);
            kit::prop_row(ui, "", |ui| {
                let can_remove =
                    !busy && self.fit.part.is_some() && !self.fit.remove_op_id.trim().is_empty();
                if theme::button(ui, Kind::Secondary, "Remove hole", can_remove).clicked() {
                    self.run_fit_job(self.fit.remove_hole(), "Hole removed.");
                }
            });
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const A: &str = "019a7bf0-0000-7000-8000-000000000001";
    const B: &str = "019a7bf0-0000-7000-8000-000000000002";

    #[test]
    fn fitting_prepares_two_distinct_typed_parts() {
        let mut panel = Panel::empty();
        panel.part = Some(format!(" {A} "));
        panel.tool = Some(B.to_owned());
        assert_eq!(
            panel
                .with_tool("select", "distinct", PartFabrication::Fit)
                .unwrap(),
            (
                ElementId::parse(A).unwrap(),
                FabricationEdit::Part(PartFabrication::Fit(ElementId::parse(B).unwrap()))
            ),
        );
        panel.tool = Some(A.to_owned());
        assert_eq!(
            panel
                .with_tool("select", "distinct", PartFabrication::Fit)
                .unwrap_err(),
            "distinct"
        );
    }

    #[test]
    fn cutting_planes_and_holes_keep_the_typed_dimensions() {
        let mut panel = Panel::empty();
        panel.part = Some(A.to_owned());
        panel.point = ["100".into(), "200".into(), "0".into()];
        panel.keep = "negative".into();
        assert_eq!(
            panel.cutting_plane().unwrap(),
            CuttingPlane {
                point_mm: [100.0, 200.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                keep: KeepSide::Negative
            }
        );
        panel.hole_kind = HoleKind::PlateRound;
        panel.local_xy = ["50".into(), "60".into()];
        assert_eq!(
            panel.make_hole().unwrap().1,
            FabricationEdit::AddHole(HoleInput::PlateRound {
                centre_mm: [50.0, 60.0],
                diameter_mm: 22.0
            })
        );
    }
}
