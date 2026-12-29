// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Part fittings, cuts, splits and holes (Apibim-com/BeamCraft#851):
//! - `Bench::Fit`: trim a part's end at a line picked in the view (`fit-end-to-line`) or flush
//!   with another part (`fit-end-to-part`, A13).
//! - `Bench::Cut`: cut a part by another part (`cut-by-part`), cut by a plane (`cut-by-plane`),
//!   chamfer an edge between two points on it (`chamfer-edge`), split a part (`split-part`) or combine two parts (`combine-parts`).
//! - `Bench::Hole`: create a round or rectangular through-hole (`add-hole`) or remove one
//!   (`remove-hole`).

use super::App;
use crate::command;
use crate::edit::{Ray, pick_point_in};
use crate::tools::ToolError;
use beamcraft_commands::worker::{
    CuttingLine, CuttingPlane, CuttingPolygon, EdgeChamfer, FabricatePart, FabricationEdit,
    FittingLine, HoleInput, PartFabrication, fabricate_part_at,
};
use beamcraft_host::control::Cancellation;
use beamcraft_model::id::{ElementId, OpId};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use steel::model::command::KeepSide;
use steel::model::edge_cut::EdgeShape;

/// One Detailing tool of the ribbon: each opens its bench in one sub-mode, so the operation is
/// one click away instead of behind a mode list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Detail {
    /// Trim part ends at two picked points.
    FitLine,
    /// Trim a part end flush with another part.
    FitPart,
    /// Cut parts at two picked points and a side.
    CutLine,
    /// Cut a part with another part's body.
    CutPart,
    /// Cut parts by a plane of three picked points and a side.
    CutPlane,
    /// Cut parts with the prism of a polygon picked in the view.
    CutPolygon,
    /// Chamfer an edge of a part between two picked points.
    ChamferEdge,
    /// Chamfer the corner of a part end at the edge clicked.
    ChamferEnd,
    /// Split parts in two at a line of two points.
    Split,
    /// Combine two parts into one.
    Combine,
}

impl Detail {
    /// Every tool in ribbon order.
    pub(crate) const ALL: [Self; 10] = [
        Self::FitLine,
        Self::FitPart,
        Self::CutLine,
        Self::CutPart,
        Self::CutPlane,
        Self::CutPolygon,
        Self::ChamferEdge,
        Self::ChamferEnd,
        Self::Split,
        Self::Combine,
    ];

    /// The ribbon caption, also the panel's title.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::FitLine => "Fit by line",
            Self::FitPart => "Fit to part",
            Self::CutLine => "Cut by line",
            Self::CutPart => "Cut by part",
            Self::CutPlane => "Cut by plane",
            Self::CutPolygon => "Cut by polygon",
            Self::ChamferEdge => "Chamfer edge",
            Self::ChamferEnd => "Chamfer end",
            Self::Split => "Split",
            Self::Combine => "Combine",
        }
    }

    /// The ribbon tooltip.
    pub(crate) const fn hint(self) -> &'static str {
        match self {
            Self::FitLine => {
                "Trim the ends of one or more parts at a line of two points; the part's middle \
                 stays"
            }
            Self::FitPart => "Trim a part end flush with a plate, beam or column",
            Self::CutLine => {
                "Cut one or more parts at a line of two points; click the side to remove"
            }
            Self::CutPart => "Cut a part with the body of another part",
            Self::CutPlane => {
                "Cut one or more parts by the plane of a face you point at; click the side to \
                 remove"
            }
            Self::ChamferEdge => {
                "Chamfer an edge of a plate, beam or column between two points on it"
            }
            Self::ChamferEnd => {
                "Chamfer an edge of a plate or of a member's end: click a face near the edge"
            }
            Self::CutPolygon => {
                "Cut a polygon out of one or more parts, seen along the view; it may cross a \
                 part's edge"
            }
            Self::Split => {
                "Split one or more parts in two at a line of two points, seen along the view"
            }
            Self::Combine => "Merge two collinear beams, or two plates in one plane, into one",
        }
    }

    /// The ribbon glyph.
    pub(crate) const fn icon(self) -> crate::theme::Icon {
        use crate::theme::Icon;
        match self {
            Self::FitLine | Self::FitPart => Icon::End,
            Self::CutLine | Self::CutPart | Self::CutPolygon => Icon::Cut,
            Self::CutPlane | Self::ChamferEdge | Self::ChamferEnd => Icon::CutPlane,
            Self::Split => Icon::Middle,
            Self::Combine => Icon::Plus,
        }
    }

    /// The bench the tool works on.
    pub(crate) const fn bench(self) -> super::workbench::Bench {
        use super::workbench::Bench;
        match self {
            Self::FitLine | Self::FitPart => Bench::Fit,
            _ => Bench::Cut,
        }
    }

    /// Whether the tool picks parts first and then its points: a line of two, or the three
    /// points of a plane.
    pub(crate) const fn is_line(self) -> bool {
        matches!(
            self,
            Self::FitLine
                | Self::CutLine
                | Self::CutPlane
                | Self::CutPolygon
                | Self::ChamferEdge
                | Self::Split
        )
    }
}

/// Sub-mode of the Fit bench (`Bench::Fit`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum FitMode {
    /// `fit-end-to-line`: the parts, then two points. The default: in a plan or elevation two
    /// points on the face to fit to are what there is to pick.
    #[default]
    ByLine,
    /// `fit-end-to-part`: the part, then the part it fits to.
    ToPart,
}

/// Sub-mode of the Cut bench (`Bench::Cut`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CutMode {
    /// `cut-by-line`: two points and the side to remove, picked in the view. The default: in a
    /// plan or elevation two points are often all there is to pick.
    #[default]
    ByLine,
    /// `cut-by-part`: boolean cut by a tool part.
    ByPart,
    /// `cut-by-plane`: half-space plane cut.
    ByPlane,
    /// `cut-by-polygon`: the prism of a polygon picked in the view.
    ByPolygon,
    /// `chamfer-edge`: an edge of one part between two points picked on it.
    Edge,
    /// An end chamfer: a `cut-by-plane` through two legs at the clicked end edge.
    Chamfer,
    /// `split-part`: split one part across a plane into two parts.
    Split,
    /// `combine-parts`: merge two colinear/coplanar parts into one.
    Combine,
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

/// The axes of the picked members, read off the accepted revision so the start and end
/// handles stay visible while a part is fitted, cut or drilled.
pub(crate) struct EndsRead {
    /// The picks and the snapshot the read belongs to.
    key: String,
    cancel: Cancellation,
    pending: Option<Receiver<Vec<crate::edit::MemberAxis>>>,
    axes: Vec<crate::edit::MemberAxis>,
}

impl Drop for EndsRead {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The Fit, Cut and Hole benches' state between frames.
pub(crate) struct Panel {
    /// The part to trim, cut or drill: a beam, a column or a plate.
    pub(crate) part: Option<String>,
    /// The tool part (`fit-end-to-part`, `cut-by-part`, `combine-parts`).
    pub(crate) tool: Option<String>,
    /// Sub-mode when on `Bench::Fit`.
    pub(crate) fit_mode: FitMode,
    /// Sub-mode when on `Bench::Cut`.
    pub(crate) cut_mode: CutMode,
    /// The parts a line fit or line cut acts on: each takes its own record of the same plane.
    pub(crate) parts: Vec<String>,
    /// Whether the parts of a line tool are chosen and the clicks now place the line.
    pub(crate) parts_done: bool,
    /// The outline of the picked parts, keyed by the picks and the snapshot.
    pub(super) highlight: (String, Vec<[[f64; 3]; 2]>),
    /// The start and end points of the picked members, read in the background.
    pub(super) ends: Option<EndsRead>,
    /// Plane point `[X, Y, Z]` in mm for `cut-by-plane` / `split-part`, or 3D hole point.
    pub(crate) point: [String; 3],
    /// Plane normal or hole axis direction `[X, Y, Z]`.
    pub(crate) normal: [String; 3],
    /// `--keep` for `cut-by-plane` and `split-part`: `positive` or `negative`.
    pub(crate) keep: String,
    /// `--new-name` for `split-part`.
    pub(crate) split_name: String,
    /// The end chamfer: its length on the clicked face in mm, and its angle to it in degrees.
    pub(crate) chamfer: [String; 2],
    /// The part just chamfered and how many cuts it had: the new cut is selected once it shows.
    pub(crate) chamfered: Option<(ElementId, usize)>,
    /// The next edge chamfer.
    pub(crate) edge: EdgeForm,
    /// Points picked so far for a line cut, world millimetres.
    pub(crate) line: Vec<[f64; 3]>,
    /// The sight direction of the second line point.
    pub(crate) line_axis: [f64; 3],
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
    /// How many revisions the running many-part batch made, set by its thread.
    pub(super) batch_revisions: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// The last outcome, shown in the status bar.
    pub(crate) note: Option<Result<String, String>>,
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self {
            part: None,
            tool: None,
            fit_mode: FitMode::default(),
            cut_mode: CutMode::default(),
            parts: Vec::new(),
            parts_done: false,
            highlight: (String::new(), Vec::new()),
            ends: None,
            point: ["0".into(), "0".into(), "0".into()],
            normal: ["0".into(), "0".into(), "1".into()],
            keep: "positive".into(),
            split_name: "Split part".into(),
            chamfer: ["20".into(), "45".into()],
            chamfered: None,
            edge: EdgeForm::default(),
            line: Vec::new(),
            line_axis: [0.0, 0.0, 1.0],
            hole_kind: HoleKind::default(),
            local_xy: ["100".into(), "100".into()],
            diameter: "22".into(),
            rect_wh: ["60".into(), "40".into()],
            remove_op_id: String::new(),
            commit_job: None,
            batch_revisions: Default::default(),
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
        self.parts.clear();
        self.parts_done = false;
        self.line.clear();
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

/// The status line of a batch over parts: every part done, some done with the failures named,
/// or the first failure when none was done. A partial batch still reloads the model.
fn batch_outcome(
    verb: &str,
    total: usize,
    failed: Vec<(String, ToolError)>,
) -> Result<String, ToolError> {
    let done = total.saturating_sub(failed.len());
    if failed.is_empty() {
        return Ok(match total {
            1 => format!("{verb} 1 part. Pick the next parts, or press Esc."),
            n => format!("{verb} {n} parts. Pick the next parts, or press Esc."),
        });
    }
    let missed = failed
        .iter()
        .map(|(label, error)| format!("{label}: {}", error.message))
        .collect::<Vec<_>>()
        .join("; ");
    if done == 0 {
        let code = failed
            .first()
            .map_or("INVALID_ARGUMENT".to_owned(), |(_, error)| {
                error.code.clone()
            });
        return Err(ToolError::local(&code, missed));
    }
    Ok(format!(
        "{verb} {done} of {total} parts. Not changed: {missed}"
    ))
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

/// The shapes of an edge chamfer and what the window calls them.
const SHAPES: &[(EdgeShape, &str)] = &[
    (EdgeShape::Straight, "Straight"),
    (EdgeShape::Round, "Round"),
    (EdgeShape::Hollow, "Hollow"),
    (EdgeShape::Square, "Square"),
];
/// How a chamfer may end: the wire tokens and what the window calls them.
const ENDS: &[(&str, &str)] = &[
    ("full", "Whole edge"),
    ("straight", "Square at the point"),
    ("bevelled", "Runs out"),
];

/// The typed fields of an edge chamfer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EdgeForm {
    pub(crate) shape: EdgeShape,
    /// How far it reaches from the edge along the first and the second face, as typed.
    pub(crate) distances: [String; 2],
    /// How it ends at the start and at the end, and the length it runs out over, as typed.
    pub(crate) ends: [(&'static str, String); 2],
}

impl Default for EdgeForm {
    fn default() -> Self {
        Self {
            shape: EdgeShape::Straight,
            distances: ["10".into(), "10".into()],
            ends: [("full", "10".into()), ("full", "10".into())],
        }
    }
}

impl From<&EdgeChamfer> for EdgeForm {
    fn from(chamfer: &EdgeChamfer) -> Self {
        let end = |(kind, length): &(String, f64)| {
            let known = ENDS.iter().find(|(token, _)| token == kind);
            let (kind, _) = known.copied().unwrap_or(("full", ""));
            let length = if *length > 0.0 { *length } else { 10.0 };
            (kind, crate::edit::mm_text(length))
        };
        let [start, stop] = &chamfer.ends;
        Self {
            shape: EdgeShape::parse(&chamfer.shape).unwrap_or(EdgeShape::Straight),
            distances: chamfer.distances_mm.map(crate::edit::mm_text),
            ends: [end(start), end(stop)],
        }
    }
}

impl EdgeForm {
    /// The chamfer between `points_mm`; `first_face` names the face of the first distance.
    pub(super) fn read(
        &self,
        points_mm: [[f64; 3]; 2],
        first_face: Option<[f64; 3]>,
    ) -> Result<EdgeChamfer, String> {
        let end = |label: &str, (kind, length): &(&'static str, String)| {
            let length = if *kind == "bevelled" {
                positive_num(label, length)?
            } else {
                0.0
            };
            Ok::<_, String>(((*kind).to_owned(), length))
        };
        let [x, y] = &self.distances;
        let [start, stop] = &self.ends;
        Ok(EdgeChamfer {
            points_mm,
            first_face,
            shape: self.shape.as_str().into(),
            distances_mm: [
                positive_num("Distance X", x)?,
                positive_num("Distance Y", y)?,
            ],
            ends: [end("Start length", start)?, end("End length", stop)?],
        })
    }

    pub(super) fn rows(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        kit::prop_choice(ui, "chamfer-shape", "Type", &mut self.shape, SHAPES);
        let [x, y] = &mut self.distances;
        kit::mark_next_tooltip(ui, "From the edge along the first of its two faces.");
        kit::prop_text(ui, "Distance X, mm", x);
        kit::mark_next_tooltip(ui, "From the edge along the second of its two faces.");
        kit::prop_text(ui, "Distance Y, mm", y);
        let [start, stop] = &mut self.ends;
        for (id, label, length_label, (kind, length)) in [
            ("chamfer-start", "Start", "Start length, mm", start),
            ("chamfer-end", "End", "End length, mm", stop),
        ] {
            kit::prop_choice(ui, id, label, kind, ENDS);
            if *kind == "bevelled" {
                kit::mark_next_tooltip(ui, "The length the chamfer runs out to nothing over.");
                kit::prop_text(ui, length_label, length);
            }
        }
    }
}

/// Which point-picking tool is active: it acts on every picked part once its points are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineTool {
    /// `fit-end-to-line` on every picked part.
    Fit,
    /// `cut-by-line` on every picked part.
    Cut,
    /// `cut-by-plane` in the plane of a picked face on every picked part.
    Plane,
    /// `split-part` at a line of two points on every picked part.
    Split,
    /// `chamfer-edge` between two points on an edge of the one picked part.
    Edge,
    /// `cut-by-polygon` with a polygon of three or more points on every picked part.
    Polygon,
}

impl LineTool {
    /// How many points the tool picks before it acts or asks for the side.
    pub(crate) const fn points(self) -> usize {
        match self {
            Self::Plane => 1,
            Self::Polygon => usize::MAX,
            _ => 2,
        }
    }

    /// Whether a last click names the side to remove.
    pub(crate) const fn picks_side(self) -> bool {
        matches!(self, Self::Cut | Self::Plane)
    }
}

/// An end chamfer about to be made: its plane, and the face it cuts, for the preview.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EndChamfer {
    pub(crate) plane: CuttingPlane,
    pub(crate) face: [[f64; 3]; 4],
}

fn unit(v: [f64; 3]) -> Option<[f64; 3]> {
    let length = dot(v, v).sqrt();
    (length.is_finite() && length > 1e-12).then(|| v.map(|x| x / length))
}

/// The direction of the longest extent of a member, by power iteration on the spread of its
/// vertices.
fn longest_axis(vertices: &[[f64; 3]]) -> Option<[f64; 3]> {
    let count = vertices.len() as f64;
    let centre: [f64; 3] = std::array::from_fn(|k| {
        vertices
            .iter()
            .map(|v| v.get(k).copied().unwrap_or(0.0))
            .sum::<f64>()
            / count
    });
    // Started from the box diagonal so no axis is favoured.
    let mut axis = unit([0.577, 0.578, 0.579])?;
    for _ in 0..64 {
        let mut next = [0.0; 3];
        for v in vertices {
            let rel = sub(*v, centre);
            let weight = dot(rel, axis);
            for (slot, r) in next.iter_mut().zip(rel) {
                *slot += r * weight;
            }
        }
        axis = unit(next)?;
    }
    Some(axis)
}

/// The chamfer of the edge nearest to `point` among the `edges` of the clicked face, whose
/// outward normal is `normal`. The plane runs along that edge, `length` back from it on the
/// clicked face and at `angle` radians to that face. Of a member with this `axis` only the edges
/// of its ends count; a plate has none, and any of its edges is taken.
pub(crate) fn end_chamfer(
    edges: &[[[f64; 3]; 2]],
    point: [f64; 3],
    normal: [f64; 3],
    axis: Option<[f64; 3]>,
    length: f64,
    angle: f64,
) -> Result<EndChamfer, &'static str> {
    const NO_EDGE: &str = "Point at a flat face near the edge to chamfer.";
    let step =
        |p: [f64; 3], d: [f64; 3], t: f64| [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t];
    let n = unit(normal).ok_or(NO_EDGE)?;
    let mut nearest: Option<(f64, [f64; 3], [[f64; 3]; 2])> = None;
    for &[a, b] in edges {
        let run = sub(b, a);
        let Some(along) = unit(run) else { continue };
        let on_face = [a, b].iter().all(|p| dot(sub(*p, point), n).abs() < 0.5);
        if !on_face || axis.is_some_and(|axis| dot(axis, along).abs() > 0.8) {
            continue;
        }
        let from_a = dot(sub(point, a), along).clamp(0.0, dot(run, run).sqrt());
        let gap = sub(step(a, along, from_a), point);
        let distance = dot(gap, gap).sqrt();
        if nearest.is_none_or(|(best, ..)| distance < best) {
            nearest = Some((distance, along, [a, b]));
        }
    }
    let (_, along, [start, end]) = nearest.ok_or(NO_EDGE)?;
    // Across the face to the edge.
    let to_edge = sub(start, point);
    let outward = unit(step(to_edge, along, -dot(to_edge, along))).ok_or(NO_EDGE)?;
    let depth = length * angle.tan();
    let plane_normal =
        unit(step(outward.map(|x| x * angle.sin()), n, angle.cos())).ok_or(NO_EDGE)?;
    let on_face = |p| step(p, outward, -length);
    let below = |p| step(p, n, -depth);
    Ok(EndChamfer {
        plane: CuttingPlane {
            point_mm: on_face(start),
            normal: plane_normal,
            keep: KeepSide::Negative,
        },
        face: [on_face(start), on_face(end), below(end), below(start)],
    })
}

/// The unit normal of the plane through a line and a sight direction, `None` when the line
/// runs along the sight.
pub(crate) fn line_normal(a: [f64; 3], b: [f64; 3], axis: [f64; 3]) -> Option<[f64; 3]> {
    let u = sub(b, a);
    let n = cross(u, axis);
    let length = dot(n, n).sqrt();
    let scale = dot(u, u).sqrt() * dot(axis, axis).sqrt();
    (length.is_finite() && scale > 0.0 && length > 1e-6 * scale).then(|| n.map(|x| x / length))
}

/// A square of the plane through `point` with unit `normal`, centred on the point, for the
/// preview of a plane cut; `None` for a zero or non-finite normal.
pub(crate) fn plane_preview(point: [f64; 3], normal: [f64; 3]) -> Option<[[f64; 3]; 4]> {
    const HALF_MM: f64 = 600.0;
    let length = dot(normal, normal).sqrt();
    if !length.is_finite() || length <= 1e-9 {
        return None;
    }
    let n = normal.map(|x| x / length);
    // Any direction off the normal gives the square's first side.
    let [nx, ny, _] = n;
    let off = if nx.abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else if ny.abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let u = cross(n, off);
    let u = u.map(|x| x / dot(u, u).sqrt());
    let v = cross(n, u);
    let at = |su: f64, sv: f64| -> [f64; 3] {
        std::array::from_fn(|i| {
            point.get(i).copied().unwrap_or(0.0)
                + HALF_MM
                    * (su * u.get(i).copied().unwrap_or(0.0)
                        + sv * v.get(i).copied().unwrap_or(0.0))
        })
    };
    Some([at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)])
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    [ax - bx, ay - by, az - bz]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    ax * bx + ay * by + az * bz
}

impl App {
    /// The active line tool, if the bench is in one.
    pub(crate) fn line_tool(&self) -> Option<LineTool> {
        use super::workbench::Bench;
        match self.bench {
            Bench::Fit if self.fit.fit_mode == FitMode::ByLine => Some(LineTool::Fit),
            Bench::Cut if self.fit.cut_mode == CutMode::ByLine => Some(LineTool::Cut),
            Bench::Cut if self.fit.cut_mode == CutMode::ByPlane => Some(LineTool::Plane),
            Bench::Cut if self.fit.cut_mode == CutMode::Edge => Some(LineTool::Edge),
            Bench::Cut if self.fit.cut_mode == CutMode::Split => Some(LineTool::Split),
            Bench::Cut if self.fit.cut_mode == CutMode::ByPolygon => Some(LineTool::Polygon),
            _ => None,
        }
    }

    /// Whether the clicks of a line tool still choose its parts.
    pub(crate) fn fit_picking_parts(&self) -> bool {
        self.line_tool().is_some() && !self.fit.parts_done
    }

    /// Whether `detail` is the open ribbon tool.
    pub(crate) fn detail_active(&self, detail: Detail) -> bool {
        use super::workbench::Bench;
        match detail {
            Detail::FitLine => self.bench == Bench::Fit && self.fit.fit_mode == FitMode::ByLine,
            Detail::FitPart => self.bench == Bench::Fit && self.fit.fit_mode == FitMode::ToPart,
            Detail::CutLine => self.bench == Bench::Cut && self.fit.cut_mode == CutMode::ByLine,
            Detail::CutPart => self.bench == Bench::Cut && self.fit.cut_mode == CutMode::ByPart,
            Detail::CutPlane => self.bench == Bench::Cut && self.fit.cut_mode == CutMode::ByPlane,
            Detail::CutPolygon => {
                self.bench == Bench::Cut && self.fit.cut_mode == CutMode::ByPolygon
            }
            Detail::ChamferEdge => self.bench == Bench::Cut && self.fit.cut_mode == CutMode::Edge,
            Detail::ChamferEnd => self.bench == Bench::Cut && self.fit.cut_mode == CutMode::Chamfer,
            Detail::Split => self.bench == Bench::Cut && self.fit.cut_mode == CutMode::Split,
            Detail::Combine => self.bench == Bench::Cut && self.fit.cut_mode == CutMode::Combine,
        }
    }

    /// Opens a Detailing tool. A line tool takes the parts already selected (a box selection
    /// included) and goes straight to the line; with nothing selected the clicks pick parts
    /// first, finished by a middle click or Enter.
    pub(crate) fn open_detail(&mut self, detail: Detail) {
        let selected: Vec<String> = self
            .selection_ids()
            .into_iter()
            .filter(|id| self.is_part(id))
            .collect();
        self.set_bench(detail.bench());
        if self.bench != detail.bench() {
            return;
        }
        match detail {
            Detail::FitLine => self.fit.fit_mode = FitMode::ByLine,
            Detail::FitPart => self.fit.fit_mode = FitMode::ToPart,
            Detail::CutLine => self.fit.cut_mode = CutMode::ByLine,
            Detail::CutPart => self.fit.cut_mode = CutMode::ByPart,
            Detail::CutPlane => self.fit.cut_mode = CutMode::ByPlane,
            Detail::CutPolygon => self.fit.cut_mode = CutMode::ByPolygon,
            Detail::ChamferEdge => self.fit.cut_mode = CutMode::Edge,
            Detail::ChamferEnd => self.fit.cut_mode = CutMode::Chamfer,
            Detail::Split => self.fit.cut_mode = CutMode::Split,
            Detail::Combine => self.fit.cut_mode = CutMode::Combine,
        }
        self.fit.note = None;
        if detail.is_line() {
            self.fit.parts = selected;
            if detail == Detail::ChamferEdge && self.fit.parts.len() > 1 {
                self.fit.parts.clear();
            }
            self.fit.parts_done = !self.fit.parts.is_empty();
        } else {
            self.fit.part = selected.first().cloned();
        }
    }

    /// Whether `id` names a beam, column, brace or plate of the loaded model.
    fn is_part(&self, id: &str) -> bool {
        use beamcraft_engine::ElementKind;
        self.loaded
            .as_ref()
            .zip(ElementId::parse(id).ok())
            .and_then(|(loaded, id)| loaded.snapshot.element(&id).map(|e| e.kind))
            .is_some_and(|kind| {
                !matches!(kind, ElementKind::Grid)
                    && kind.as_token() != "bolt_group"
                    && kind.as_token() != "weld"
            })
    }

    /// Ends the part picking of a line tool: the next clicks place the line. `true` when the
    /// press was taken.
    pub(crate) fn finish_fit_parts(&mut self) -> bool {
        if self.line_tool() == Some(LineTool::Polygon) && self.fit.parts_done {
            // Middle click or Enter closes the polygon and cuts.
            if self.fit.line.len() >= 3 {
                self.commit_polygon();
            } else {
                self.fit.note = Some(Err("A polygon needs at least three corners.".into()));
            }
            return true;
        }
        if !self.fit_picking_parts() {
            return false;
        }
        if self.fit.parts.is_empty() {
            self.fit.note = Some(Err("Pick at least one part first.".into()));
            return true;
        }
        self.fit.parts_done = true;
        self.fit.note = None;
        true
    }

    /// Adds the parts of an area to a line tool's picks; Shift takes them out instead.
    pub(super) fn fit_area_pick(&mut self, hits: Vec<String>, shift: bool) {
        let hits: Vec<String> = hits.into_iter().filter(|id| self.is_part(id)).collect();
        for id in hits {
            match self.fit.parts.iter().position(|p| *p == id) {
                Some(at) if shift => {
                    self.fit.parts.remove(at);
                }
                Some(_) => {}
                None => self.fit.parts.push(id),
            }
        }
        self.fit.note = None;
        if self.line_tool() == Some(LineTool::Edge) {
            // An edge belongs to one part.
            self.fit.parts.truncate(1);
            self.fit.parts_done = !self.fit.parts.is_empty();
        }
    }

    /// Outlines the picked parts of the Fit, Cut and Hole benches, as the Bolt bench does, and
    /// marks the start and end points of the picked members (of the selection when nothing is
    /// picked, as after a cut), as the Select bench shows them.
    pub(super) fn paint_fit_parts(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
        view: &crate::camera::View,
    ) {
        let Some(loaded) = &self.loaded else {
            return;
        };
        let ids: Vec<String> = self
            .fit
            .parts
            .iter()
            .chain(self.fit.part.iter())
            .chain(self.fit.tool.iter())
            .cloned()
            .collect();
        let token = loaded.snapshot.token().as_str().to_owned();
        let origin = loaded.summary.origin_mm;
        let painter = ui.painter_at(rect);
        if !ids.is_empty() {
            let key = format!("{}|{token}", ids.join(","));
            if self.fit.highlight.0 != key {
                let edges = ids
                    .iter()
                    .flat_map(|id| super::work_area::selection_edges(&loaded.snapshot, id))
                    .collect();
                self.fit.highlight = (key, edges);
            }
            super::draw_selection(&painter, rect, view, origin, &self.fit.highlight.1, None);
        }
        let ends: Vec<String> = if ids.is_empty() {
            self.selection_ids()
                .into_iter()
                .filter(|id| self.is_part(id))
                .take(100)
                .collect()
        } else {
            ids
        };
        if ends.is_empty() {
            return;
        }
        self.poll_fit_ends(format!("{}|{token}", ends.join(",")), ends);
        // The start and end points of each picked member, as the Select bench shows them.
        let axes = self
            .fit
            .ends
            .as_ref()
            .map_or(&[][..], |read| &read.axes[..]);
        for axis in axes {
            for end in [crate::edit::AxisEnd::Start, crate::edit::AxisEnd::End] {
                let Some(pos) = super::contour_grips::project(&axis.world(end), origin, view, rect)
                else {
                    continue;
                };
                let square = egui::Rect::from_center_size(pos, egui::Vec2::splat(7.0));
                painter.rect_filled(square, 1.0, egui::Color32::WHITE);
                painter.rect_stroke(
                    square,
                    1.0,
                    egui::Stroke::new(1.5, crate::theme::BRAND),
                    egui::StrokeKind::Outside,
                );
            }
        }
    }

    /// Starts or collects the background read of the picked members' axes for `key`.
    fn poll_fit_ends(&mut self, key: String, ids: Vec<String>) {
        if let Some(read) = &mut self.fit.ends
            && read.key == key
        {
            if let Some(pending) = &read.pending {
                match pending.try_recv() {
                    Ok(axes) => {
                        read.axes = axes;
                        read.pending = None;
                    }
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => read.pending = None,
                }
            }
            return;
        }
        // The old handles stay drawn until the new read lands, so a cut does not blink them.
        let axes = self
            .fit
            .ends
            .take()
            .map(|mut read| std::mem::take(&mut read.axes))
            .unwrap_or_default();
        let cancel = Cancellation::default();
        let (tx, rx) = channel();
        let store = self.source.store.clone();
        let job_cancel = cancel.clone();
        let started = std::thread::Builder::new()
            .name("beamcraft-fit-ends".into())
            .spawn(move || {
                let Ok(worker) = command::model_worker() else {
                    return;
                };
                let axes = ids
                    .iter()
                    .filter_map(|id| command::lookup(&worker, &store, id, &job_cancel).ok())
                    .filter_map(|details| details.member_axis())
                    .collect();
                let _ = tx.send(axes);
            })
            .is_ok();
        self.fit.ends = Some(EndsRead {
            key,
            cancel,
            pending: started.then_some(rx),
            axes,
        });
    }

    /// The part a click along `ray` takes for the armed tool and where it meets it.
    pub(crate) fn part_under(&self, ray: Ray) -> Result<Option<(String, [f64; 3])>, ToolError> {
        let Some(loaded) = &self.loaded else {
            return Ok(None);
        };
        match self.views.active_view() {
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
            None => pick_point_in(&loaded.snapshot, &ray).map(|opt| opt.map(|(pt, id)| (id, pt))),
        }
    }

    /// The first click picks the part to trim, the second the plate. Only what the active view
    /// shows can be picked, and the selection switches apply, as they do to selection.
    pub(crate) fn fit_click(&mut self, ray: Ray) {
        if self.other_command_running() || self.fit.busy() {
            return;
        }
        let picked = self.part_under(ray);
        if self.line_tool().is_some() {
            if self.fit.parts_done {
                self.line_click(ray);
                return;
            }
            // Picking parts: a click toggles the part under the pointer.
            match picked {
                Ok(Some((id, _))) => {
                    match self.fit.parts.iter().position(|p| *p == id) {
                        Some(at) => {
                            self.fit.parts.remove(at);
                        }
                        None => self.fit.parts.push(id),
                    }
                    // An edge belongs to one part: the next clicks are its points.
                    self.fit.parts_done =
                        self.line_tool() == Some(LineTool::Edge) && !self.fit.parts.is_empty();
                    self.fit.note = None;
                }
                Ok(None) => {
                    self.fit.note = Some(Err("No part was hit; aim at a model face.".into()));
                }
                Err(error) => self.fit.note = Some(Err(error.to_string())),
            }
            return;
        }
        match picked {
            Ok(Some((id, pt))) => {
                let snapped_pt = self.creation_point(ray, false).unwrap_or(pt);
                if self.bench == super::workbench::Bench::Cut
                    && self.fit.cut_mode == CutMode::Chamfer
                {
                    // One click on a side face near the end is the whole chamfer.
                    self.chamfer_click(&id, ray);
                    return;
                }
                if self.bench == super::workbench::Bench::Hole {
                    self.fit.part = Some(id);
                    self.fit.point = snapped_pt.map(|v| format!("{:.1}", v));
                    self.fit.note = None;
                    // The part and the point are all a hole needs: it is made at once.
                    self.start_hole_commit();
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

    /// The end chamfer a click along `ray` makes, on the part it meets.
    pub(crate) fn chamfer_at(&self, id: &str, ray: Ray) -> Result<EndChamfer, String> {
        let [length, angle] = &self.fit.chamfer;
        let length = positive_num("Length", length)?;
        let angle = positive_num("Angle", angle)?;
        if angle >= 90.0 {
            return Err("Angle: enter less than 90 degrees.".into());
        }
        let (point, normal) = self
            .face_plane(ray)
            .ok_or("Point at a flat face near the edge to chamfer.")?;
        let not_loaded = "The part's geometry is not loaded yet.";
        let snapshot = &self.loaded.as_ref().ok_or(not_loaded)?.snapshot;
        let element = ElementId::parse(id)
            .ok()
            .and_then(|id| snapshot.element(&id))
            .ok_or(not_loaded)?;
        let axis = match element.kind {
            beamcraft_engine::ElementKind::Plate => None,
            _ => longest_axis(&self.world_vertices(id).ok_or(not_loaded)?),
        };
        let edges = super::work_area::selection_edges(snapshot, id);
        end_chamfer(&edges, point, normal, axis, length, angle.to_radians()).map_err(str::to_owned)
    }

    /// Chamfers part `id` at the edge nearest the face point under `ray`.
    fn chamfer_click(&mut self, id: &str, ray: Ray) {
        let prepared = self.chamfer_at(id, ray).and_then(|chamfer| {
            ElementId::parse(id)
                .map(|target| (target, FabricationEdit::CutPlane(chamfer.plane)))
                .map_err(|error| error.to_string())
        });
        self.fit.part = Some(id.to_owned());
        self.fit.chamfered = prepared
            .as_ref()
            .ok()
            .map(|(part, _)| (*part, self.cuts_of(*part)));
        self.run_fit_job(prepared, "End chamfered.");
    }

    /// The world positions of a part's mesh vertices, from the loaded snapshot.
    fn world_vertices(&self, id: &str) -> Option<Vec<[f64; 3]>> {
        let loaded = self.loaded.as_ref()?;
        let entry = loaded.snapshot.element(&ElementId::parse(id).ok()?)?;
        let mesh = loaded.snapshot.mesh_at(entry.full.mesh_slot)?;
        let bytes = mesh.bytes();
        let count = usize::try_from(mesh.vertex_count()).ok()?;
        let mut out = Vec::with_capacity(count);
        for index in 0..count {
            let at = 32 + index * 24;
            let mut local = [0.0; 3];
            for (k, slot) in local.iter_mut().enumerate() {
                let raw = bytes.get(at + k * 8..at + k * 8 + 8)?;
                *slot = f64::from_le_bytes(raw.try_into().ok()?);
            }
            let rotated = beamcraft_engine::solid::rotate_vector(local, entry.orientation_xyzw);
            out.push(std::array::from_fn(|k| {
                rotated.get(k).copied().unwrap_or(0.0)
                    + entry.placement_mm.get(k).copied().unwrap_or(0.0)
            }));
        }
        Some(out)
    }

    /// The typed plane of a plane cut as point and unit normal, when it reads.
    pub(crate) fn fit_plane_typed(&self) -> Option<([f64; 3], [f64; 3])> {
        let plane = self.fit.cutting_plane().ok()?;
        Some((plane.point_mm, plane.normal))
    }

    /// The plane of the part face under `ray`: the hit point and the face's outward normal.
    /// Only what the active view shows is hit, as for every pick.
    pub(crate) fn face_plane(&self, ray: Ray) -> Option<([f64; 3], [f64; 3])> {
        let loaded = self.loaded.as_ref()?;
        let filter = beamcraft_engine::query::pick::SelectionFilter::ALL;
        let hit = match self.views.active_view() {
            Some(view) => beamcraft_engine::views::pick_visible_except(
                &loaded.snapshot,
                view,
                ray.origin,
                ray.direction,
                filter,
                &std::collections::BTreeSet::new(),
                self.cut.as_ref(),
                false,
            ),
            None => beamcraft_engine::views::pick_kept(
                &loaded.snapshot,
                ray.origin,
                ray.direction,
                filter,
                &std::collections::BTreeSet::new(),
                self.cut.as_ref(),
                false,
            ),
        }
        .ok()??;
        Some((hit.point_world_mm, hit.normal_world?))
    }

    /// The clicks after the parts of a point-picking tool: its points (two for a line, three
    /// for a plane), then for a cut the side to remove. A fit keeps each part's middle and a
    /// split keeps both halves, so they act on their last point.
    fn line_click(&mut self, ray: Ray) {
        let Some(tool) = self.line_tool() else {
            return;
        };
        if tool == LineTool::Plane && self.fit.line.is_empty() {
            // The plane of the face under the pointer; the typed plane follows it, so it can
            // still be adjusted before the side click or Apply.
            match self.face_plane(ray) {
                Some((point, normal)) => {
                    self.fit.line.push(point);
                    self.fit.point = point.map(|v| format!("{v:.1}"));
                    self.fit.normal = normal.map(|v| format!("{v:.4}"));
                    self.fit.note = None;
                }
                None => {
                    self.fit.note = Some(Err("Point at a face of a part to take its plane.".into()))
                }
            }
            return;
        }
        if self.fit.line.len() < tool.points() {
            match self.creation_point(ray, false) {
                // Clicking the first corner again closes the polygon.
                Ok(point)
                    if tool == LineTool::Polygon
                        && self.fit.line.len() >= 3
                        && self.fit.line.first().is_some_and(|first| {
                            dot(sub(point, *first), sub(point, *first)) <= 1e-6
                        }) =>
                {
                    self.commit_polygon();
                    return;
                }
                Ok(point) => {
                    self.fit.line.push(point);
                    self.fit.line_axis = ray.direction;
                    self.fit.note = None;
                }
                Err(error) => {
                    self.fit.note = Some(Err(error.to_string()));
                    return;
                }
            }
            if self.fit.line.len() < tool.points() {
                return;
            }
            if tool.picks_side() {
                return;
            }
        }
        let edit = match (tool, self.fit.line.as_slice()) {
            (LineTool::Fit, [a, b]) => FabricationEdit::FitLine(FittingLine {
                point_a_mm: *a,
                point_b_mm: *b,
                axis: self.fit.line_axis,
            }),
            (LineTool::Edge, [a, b]) => match self.fit.edge.read([*a, *b], None) {
                Ok(chamfer) => FabricationEdit::ChamferEdge(chamfer),
                Err(message) => {
                    self.fit.line.pop();
                    self.fit.note = Some(Err(message));
                    return;
                }
            },
            // The plane holds the sight lines, so any point ahead on this ray names the side.
            (LineTool::Cut, [a, b]) => FabricationEdit::CutLine(CuttingLine {
                point_a_mm: *a,
                point_b_mm: *b,
                axis: self.fit.line_axis,
                remove_mm: std::array::from_fn(|i| {
                    ray.origin.get(i).copied().unwrap_or(0.0)
                        + 1000.0 * ray.direction.get(i).copied().unwrap_or(0.0)
                }),
            }),
            (LineTool::Split, [a, b]) => {
                let Some(normal) = line_normal(*a, *b, self.fit.line_axis) else {
                    self.fit.line.pop();
                    self.fit.note = Some(Err(
                        "The line runs along the view; pick a second point to the side.".into(),
                    ));
                    return;
                };
                let name = self.fit.split_name.trim();
                if name.is_empty() {
                    self.fit.line.clear();
                    self.fit.note = Some(Err("New part name: enter a name first.".into()));
                    return;
                }
                FabricationEdit::Part(PartFabrication::Split {
                    name: name.to_owned(),
                    plane: CuttingPlane {
                        point_mm: *a,
                        normal,
                        keep: KeepSide::Positive,
                    },
                })
            }
            // The side click is a point on the model: the part keeps the other side.
            (LineTool::Plane, [_]) => {
                let mut plane = match self.fit.cutting_plane() {
                    Ok(plane) => plane,
                    Err(message) => {
                        self.fit.note = Some(Err(message));
                        return;
                    }
                };
                let side = match self.creation_point(ray, false) {
                    Ok(point) => dot(sub(point, plane.point_mm), plane.normal),
                    Err(error) => {
                        self.fit.note = Some(Err(error.to_string()));
                        return;
                    }
                };
                if !side.is_finite() || side.abs() <= 1e-3 * dot(plane.normal, plane.normal).sqrt()
                {
                    self.fit.note = Some(Err(
                        "That point is on the plane; click clearly on the side to remove.".into(),
                    ));
                    return;
                }
                plane.keep = if side > 0.0 {
                    KeepSide::Negative
                } else {
                    KeepSide::Positive
                };
                FabricationEdit::CutPlane(plane)
            }
            _ => return,
        };
        self.run_line_batch(tool, edit);
    }

    /// Cuts every picked part with the prism of the picked polygon, along the view.
    fn commit_polygon(&mut self) {
        let edit = FabricationEdit::CutPolygon(CuttingPolygon {
            points_mm: self.fit.line.clone(),
            axis: self.fit.line_axis,
        });
        self.run_line_batch(LineTool::Polygon, edit);
    }

    /// Runs `edit` on every picked part of the point-picking tool `tool`.
    fn run_line_batch(&mut self, tool: LineTool, edit: FabricationEdit) {
        let mut jobs = Vec::with_capacity(self.fit.parts.len());
        for id in &self.fit.parts {
            match ElementId::parse(id) {
                Ok(target) => jobs.push((target, self.part_label(id), edit.clone())),
                Err(error) => {
                    self.fit.note = Some(Err(error.to_string()));
                    return;
                }
            }
        }
        let verb = match tool {
            LineTool::Fit => "Fitted",
            LineTool::Cut | LineTool::Plane | LineTool::Polygon => "Cut",
            LineTool::Split => "Split",
            LineTool::Edge => "Chamfered",
        };
        self.run_fit_batch(jobs, verb);
    }

    /// Applies one edit to every picked part, each as its own record of the same plane. A part
    /// the plane misses is reported and the others still take theirs.
    fn run_fit_batch(
        &mut self,
        jobs: Vec<(ElementId, String, FabricationEdit)>,
        verb: &'static str,
    ) {
        if self.other_command_running() {
            self.fit.note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        if jobs.is_empty() {
            self.fit.note = Some(Err("Pick at least one part first.".into()));
            return;
        }
        let store = self.source.store.clone();
        let actor = self.source.actor.clone();
        let (tx, rx) = channel();
        let revisions = std::sync::Arc::clone(&self.fit.batch_revisions);
        revisions.store(0, std::sync::atomic::Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name("beamcraft-fit-cut-batch".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let total = jobs.len();
                    let mut failed: Vec<(String, ToolError)> = Vec::new();
                    for (target, label, edit) in jobs {
                        let control = command::control_for(Cancellation::default())?;
                        let request = FabricatePart {
                            store: store.clone(),
                            actor: actor.clone(),
                            target,
                            edit,
                        };
                        if let Err(error) = fabricate_part_at(&worker, request, &control) {
                            failed.push((label, ToolError::from(error)));
                        }
                    }
                    revisions.store(
                        total.saturating_sub(failed.len()),
                        std::sync::atomic::Ordering::SeqCst,
                    );
                    batch_outcome(verb, total, failed)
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
            // Commits on its third click, not from the action bar.
            CutMode::ByLine | CutMode::ByPolygon | CutMode::Edge | CutMode::Chamfer => return,
            CutMode::ByPart => (
                fit.with_tool(
                    "Pick the part to cut, then the cutting part.",
                    "A part cannot cut itself; pick a different cutting part.",
                    PartFabrication::Cut,
                ),
                "Part cut applied.",
            ),
            // Point-picking tools: a split acts on its second point; a plane cut on its side
            // click, or from the action bar with the typed plane.
            CutMode::Split => return,
            CutMode::ByPlane => {
                let edit = match fit.cutting_plane() {
                    Ok(plane) => FabricationEdit::CutPlane(plane),
                    Err(message) => {
                        self.fit.note = Some(Err(message));
                        return;
                    }
                };
                self.run_line_batch(LineTool::Plane, edit);
                return;
            }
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
                && matches!(
                    self.fit.cut_mode,
                    CutMode::ByPart
                        | CutMode::Combine
                        | CutMode::ByLine
                        | CutMode::ByPlane
                        | CutMode::ByPolygon
                        | CutMode::Edge
                        | CutMode::Split
                ))
        {
            self.fit.clear_placement();
        }
        match result {
            Ok(msg) => {
                if self.bench == super::workbench::Bench::Select {
                    self.props_note = Some(Ok(msg.clone()));
                }
                self.fit.note = Some(Ok(msg));
                self.reload();
                // The next change of a cut starts from what this one stored.
                if self.bench == super::workbench::Bench::Select {
                    self.refresh_selection();
                }
                // A many-part batch is one undo step while nothing else changes the model.
                let made = self
                    .fit
                    .batch_revisions
                    .swap(0, std::sync::atomic::Ordering::SeqCst);
                self.history_group = (made > 1).then_some(super::HistoryGroup {
                    count: made,
                    undo: true,
                    at: self.reloads,
                });
            }
            Err(error) => {
                self.fit.chamfered = None;
                if error.code == "OUTCOME_UNKNOWN" {
                    self.reload();
                }
                if self.bench == super::workbench::Bench::Select {
                    self.props_note = Some(Err(error.to_string()));
                }
                self.fit.note = Some(Err(error.to_string()));
            }
        }
    }

    /// Bottom action bar for `Bench::Fit`.
    pub(crate) fn fit_actions(&mut self, ui: &mut egui::Ui) {
        if self.line_tool().is_some() {
            self.line_tool_actions(ui);
            return;
        }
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

    /// Bottom action bar of a line tool: while parts are picked, the primary action goes on to
    /// the line, as a middle click does; the line itself commits from the view.
    fn line_tool_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.fit.busy() || self.other_command_running();
        let picking = self.fit_picking_parts();
        // Once the parts are in, a plane cut also applies the typed plane from here.
        let typed_plane = !picking && self.line_tool() == Some(LineTool::Plane);
        let (label, can) = if typed_plane {
            ("Apply cut", !busy && !self.fit.parts.is_empty())
        } else {
            let label = match self.line_tool() {
                Some(LineTool::Plane) => "Pick the plane",
                Some(LineTool::Polygon) => "Pick the polygon",
                Some(LineTool::Edge) => "Pick the edge",
                _ => "Pick the line",
            };
            (label, !busy && picking && !self.fit.parts.is_empty())
        };
        let done = crate::kit::actions(ui, label, can, "Cancel", busy);
        if done.primary {
            if typed_plane {
                self.start_cut_commit();
            } else {
                self.finish_fit_parts();
            }
        }
        if done.cancel {
            self.fit.clear_placement();
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// What the Fit, Cut or Hole tool waits for next, for the status bar.
    pub(crate) fn fit_prompt(&self) -> Option<&'static str> {
        use super::workbench::Bench;
        if let Some(tool) = self.line_tool() {
            return Some(match (self.fit.parts_done, self.fit.line.len(), tool) {
                (false, _, LineTool::Edge) => "Click the part whose edge is chamfered.",
                (true, 0, LineTool::Edge) => "Click the start of the chamfer on an edge.",
                (true, _, LineTool::Edge) => {
                    "Click the end of the chamfer on the same edge: the chamfer is made at once."
                }
                (false, _, _) => {
                    "Click parts or drag a box around them (Shift takes them out), then \
                     middle-click or press Enter."
                }
                (true, 0, LineTool::Plane) => {
                    "Point at a face of a part: its plane is shown. Click to take it."
                }
                (true, 0, LineTool::Polygon) => "Click the first corner of the polygon.",
                (true, 1 | 2, LineTool::Polygon) => "Click the next corner.",
                (true, _, LineTool::Polygon) => {
                    "Click the next corner; click the first corner, middle-click or press Enter \
                     to cut."
                }
                (true, 0, _) => "Click the first point of the line.",
                (true, 1, LineTool::Fit) => {
                    "Click the second point: each part's end is trimmed at the line and its \
                     middle stays."
                }
                (true, 1, LineTool::Split) => {
                    "Click the second point: each part is split at the line, seen along the \
                     view."
                }
                (true, 1, LineTool::Cut) => "Click the second point.",
                (true, _, _) => "Click the side to remove.",
            });
        }
        let first = self.fit.part.is_none();
        Some(match (self.bench, self.fit.cut_mode) {
            (Bench::Fit, _) if first => "Click the beam, column or plate whose end is trimmed.",
            (Bench::Fit, _) => {
                "Click the part the end fits to; the nearer end is trimmed flush with its face."
            }
            (Bench::Cut, CutMode::Chamfer) => {
                "Point at a face near an edge: the red face shows the cut. Click to make it."
            }
            (Bench::Cut, CutMode::Combine) if first => "Click the main part.",
            (Bench::Cut, CutMode::Combine) => "Click the part to merge into it.",
            (Bench::Cut, _) if first => "Click the part to cut.",
            (Bench::Cut, _) => "Click the cutting part.",
            (Bench::Hole, _) => "Click the part to drill: the hole goes where you click.",
            _ => return None,
        })
    }

    /// The parts section of a line tool: the picks by name and a reset.
    fn line_tool_section(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        kit::section(ui, "line-tool", "Parts", true, |ui| {
            let labels: Vec<String> = self
                .fit
                .parts
                .iter()
                .map(|id| self.part_label(id))
                .collect();
            if labels.is_empty() {
                kit::prop_info(ui, "Parts", None, "—");
            }
            for (index, label) in labels.iter().enumerate() {
                kit::prop_info(ui, if index == 0 { "Parts" } else { "" }, Some(label), "");
            }
            let any = !self.fit.parts.is_empty() || !self.fit.line.is_empty();
            kit::prop_row(ui, "", |ui| {
                if ui
                    .add_enabled(any && !self.fit.busy(), egui::Button::new("Clear picks"))
                    .clicked()
                {
                    self.fit.clear_placement();
                }
            });
            if self.fit.parts_done {
                kit::prop_row(ui, "", |ui| {
                    if ui
                        .add_enabled(!self.fit.busy(), egui::Button::new("Change parts"))
                        .clicked()
                    {
                        self.fit.parts_done = false;
                        self.fit.line.clear();
                    }
                });
            }
        });
    }

    /// Bottom action bar for `Bench::Cut`.
    pub(crate) fn cut_part_actions(&mut self, ui: &mut egui::Ui) {
        if self.line_tool().is_some() {
            self.line_tool_actions(ui);
            return;
        }
        let busy = self.fit.busy() || self.other_command_running();
        let primary = match self.fit.cut_mode {
            CutMode::ByPart | CutMode::ByPlane | CutMode::ByLine | CutMode::ByPolygon => {
                "Apply cut"
            }
            CutMode::Split => "Split part",
            CutMode::Combine => "Combine",
            CutMode::Edge | CutMode::Chamfer => "Chamfer",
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
        ui.set_max_width(ui.available_width());
        if self.fit.fit_mode == FitMode::ByLine {
            kit::type_box(ui, Detail::FitLine.icon(), Detail::FitLine.label());
            self.line_tool_section(ui);
            return;
        }
        kit::type_box(ui, Detail::FitPart.icon(), Detail::FitPart.label());
        let part = self.fit.part.as_deref().map(|id| self.part_label(id));
        let tool = self.fit.tool.as_deref().map(|id| self.part_label(id));
        kit::section(ui, "fit", "Parts", true, |ui| {
            kit::prop_info(ui, "Part to trim", part.as_deref(), "—");
            kit::prop_info(ui, "Fit to", tool.as_deref(), "—");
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
        ui.set_max_width(ui.available_width());
        let detail = match self.fit.cut_mode {
            CutMode::ByLine => Detail::CutLine,
            CutMode::ByPart => Detail::CutPart,
            CutMode::ByPlane => Detail::CutPlane,
            CutMode::ByPolygon => Detail::CutPolygon,
            CutMode::Edge => Detail::ChamferEdge,
            CutMode::Chamfer => Detail::ChamferEnd,
            CutMode::Split => Detail::Split,
            CutMode::Combine => Detail::Combine,
        };
        kit::type_box(ui, detail.icon(), detail.label());
        match detail {
            Detail::CutLine | Detail::CutPolygon => {
                self.line_tool_section(ui);
                return;
            }
            Detail::Split => {
                self.line_tool_section(ui);
                kit::section(ui, "split-part", "New part", true, |ui| {
                    super::field(ui, "Name", &mut self.fit.split_name);
                });
                return;
            }
            Detail::CutPlane => {
                self.line_tool_section(ui);
                self.typed_plane_section(ui);
                return;
            }
            Detail::ChamferEdge => {
                self.line_tool_section(ui);
                kit::section(ui, "chamfer-edge", "Chamfer", true, |ui| {
                    self.fit.edge.rows(ui);
                });
                return;
            }
            Detail::ChamferEnd => {
                kit::section(ui, "chamfer-end", "Chamfer", true, |ui| {
                    let [length, angle] = &mut self.fit.chamfer;
                    super::field(ui, "Length, mm", length);
                    super::field(ui, "Angle, °", angle);
                });
                return;
            }
            _ => {}
        }
        if self.fit.part.is_none()
            && let Some(sel) = self.editor.selected()
        {
            self.fit.part = Some(sel.id.clone());
        }
        let part = self.fit.part.as_deref().map(|id| self.part_label(id));
        let tool = self.fit.tool.as_deref().map(|id| self.part_label(id));
        kit::section(ui, "cut-part", "Operation", true, |ui| {
            kit::prop_info(
                ui,
                if self.fit.cut_mode == CutMode::Combine {
                    "Survivor part"
                } else {
                    "Target part"
                },
                part.as_deref(),
                "—",
            );
            match self.fit.cut_mode {
                CutMode::ByLine
                | CutMode::ByPlane
                | CutMode::ByPolygon
                | CutMode::Split
                | CutMode::Edge
                | CutMode::Chamfer => {}
                CutMode::ByPart | CutMode::Combine => {
                    kit::prop_info(
                        ui,
                        if self.fit.cut_mode == CutMode::Combine {
                            "Part to merge"
                        } else {
                            "Cutting part"
                        },
                        tool.as_deref(),
                        "—",
                    );
                }
            }
        });
    }

    /// The plane of a plane cut: filled in by the three picked points, and open to typing.
    /// The side click decides the side; Apply cut uses Keep side.
    fn typed_plane_section(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        kit::section(ui, "cut-plane", "Plane", true, |ui| {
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
            kit::prop_info(ui, "Target part", self.fit.part.as_deref(), "—");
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
    fn a_batch_over_parts_names_what_it_did_not_change() {
        let refused = |message: &str| ToolError::local("UNSUPPORTED_GEOMETRY", message);
        assert_eq!(
            batch_outcome("Cut", 3, Vec::new()).unwrap(),
            "Cut 3 parts. Pick the next parts, or press Esc."
        );
        assert_eq!(
            batch_outcome(
                "Fitted",
                2,
                vec![("Beam · 0000f1".into(), refused("misses"))]
            )
            .unwrap(),
            "Fitted 1 of 2 parts. Not changed: Beam · 0000f1: misses"
        );
        let none = batch_outcome("Cut", 1, vec![("Plate · 0000e5".into(), refused("misses"))])
            .unwrap_err();
        assert_eq!(none.code, "UNSUPPORTED_GEOMETRY");
        assert_eq!(none.message, "Plate · 0000e5: misses");
    }

    #[test]
    fn each_detailing_tool_opens_its_mode_and_a_line_tool_picks_parts_first() {
        let Some(mut app) = super::super::tests::headless() else {
            return;
        };
        for tool in Detail::ALL {
            app.open_detail(tool);
            assert_eq!(app.bench, tool.bench(), "{tool:?}");
            assert!(app.detail_active(tool), "{tool:?}");
            assert_eq!(
                Detail::ALL
                    .iter()
                    .filter(|t| app.detail_active(**t))
                    .count(),
                1,
                "{tool:?} must be the only active tool"
            );
            assert_eq!(app.line_tool().is_some(), tool.is_line(), "{tool:?}");
        }
        app.open_detail(Detail::CutLine);
        // Nothing was selected: the clicks pick parts, and finishing needs one.
        assert!(app.fit_picking_parts());
        assert!(app.finish_fit_parts());
        assert!(app.fit_picking_parts());
        assert!(matches!(app.fit.note, Some(Err(_))));
        app.fit.parts = vec![A.to_owned(), B.to_owned()];
        assert!(app.finish_fit_parts());
        assert!(!app.fit_picking_parts());
        assert!(app.picking_point());
        // An edge belongs to one part, so its tool goes on to the points by itself.
        app.open_detail(Detail::ChamferEdge);
        assert!(app.fit_picking_parts());
        app.fit.parts = vec![A.to_owned(), B.to_owned()];
        app.fit_area_pick(Vec::new(), false);
        assert_eq!(app.fit.parts, [A]);
        assert!(!app.fit_picking_parts() && app.picking_point());
        // It finds edges with the switch for the nearest point off; the other tools do not.
        app.selection.snap_nearest = false;
        let edge = beamcraft_engine::query::pick::SnapKind::Edge;
        let (kinds, nearest) = app.placement_snaps();
        assert!(kinds.contains(&edge) && nearest);
        app.open_detail(Detail::CutPlane);
        let (kinds, nearest) = app.placement_snaps();
        assert!(!kinds.contains(&edge) && !nearest);
        assert_eq!(app.line_tool(), Some(LineTool::Plane));
        assert_eq!(LineTool::Plane.points(), 1);
        assert!(LineTool::Plane.picks_side() && !LineTool::Split.picks_side());
        // Another tool starts clean.
        app.open_detail(Detail::FitLine);
        assert!(app.fit.parts.is_empty());
        assert!(app.fit_picking_parts());
        assert!(!app.picking_point());
    }

    #[test]
    fn a_polygon_cut_closes_on_enter_once_it_has_three_corners() {
        let Some(mut app) = super::super::tests::headless() else {
            return;
        };
        app.open_detail(Detail::CutPolygon);
        assert_eq!(app.line_tool(), Some(LineTool::Polygon));
        assert!(!LineTool::Polygon.picks_side());
        app.fit.parts = vec![A.to_owned()];
        assert!(app.finish_fit_parts());
        assert!(app.picking_point());
        app.fit.line = vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]];
        app.fit.line_axis = [0.0, 0.0, -1.0];
        // Two corners are no polygon: Enter explains and keeps the picks.
        assert!(app.finish_fit_parts());
        assert!(matches!(app.fit.note, Some(Err(_))));
        assert_eq!(app.fit.line.len(), 2);
        assert!(app.fit.commit_job.is_none());
        app.fit.line.push([100.0, 100.0, 0.0]);
        assert!(app.finish_fit_parts());
        assert!(app.fit.commit_job.is_some(), "{:?}", app.fit.note);
    }

    #[test]
    fn an_end_chamfer_cuts_the_edge_nearest_the_click() {
        // The top face of a square plate, 0..500, whose longest extent names no direction, and
        // an edge below it.
        let corners = [
            [0.0, 0.0, 10.0],
            [500.0, 0.0, 10.0],
            [500.0, 500.0, 10.0],
            [0.0, 500.0, 10.0],
        ];
        let mut edges: Vec<[[f64; 3]; 2]> =
            (0..4).map(|i| [corners[i], corners[(i + 1) % 4]]).collect();
        edges.push([[490.0, 0.0, 0.0], [490.0, 500.0, 0.0]]);
        let up = [0.0, 0.0, 1.0];
        let angle = 30f64.to_radians();
        let made = end_chamfer(&edges, [480.0, 200.0, 10.0], up, None, 20.0, angle).unwrap();
        let side = |p: [f64; 3]| dot(sub(p, made.plane.point_mm), made.plane.normal);
        let depth = 20.0 * angle.tan();
        for y in [0.0, 500.0] {
            assert!(side([480.0, y, 10.0]).abs() < 1e-9);
            assert!(side([500.0, y, 10.0 - depth]).abs() < 1e-9);
        }
        assert!(made.face.iter().all(|p| side(*p).abs() < 1e-9));
        // The edge goes, the body stays.
        assert!(side([500.0, 250.0, 10.0]) > 0.0);
        assert!(side([250.0, 250.0, 5.0]) < 0.0);
        assert_eq!(made.plane.keep, KeepSide::Negative);
        // Of a member along X only the edges of the ends count.
        let end = end_chamfer(
            &edges,
            [450.0, 499.0, 10.0],
            up,
            Some([1.0, 0.0, 0.0]),
            20.0,
            angle,
        )
        .unwrap();
        assert!(end.plane.normal[0] > 0.0 && end.plane.normal[1].abs() < 1e-9);
        assert!(end_chamfer(&[], [0.0; 3], up, None, 20.0, angle).is_err());
        assert!(longest_axis(&corners).is_some());
    }

    #[test]
    fn an_edge_chamfer_reads_its_form_and_shows_it_again() {
        let mut form = EdgeForm {
            shape: EdgeShape::Round,
            distances: ["12".into(), "8.5".into()],
            ends: [("bevelled", "30".into()), ("straight", "x".into())],
        };
        let points = [[0.0; 3], [100.0, 0.0, 0.0]];
        let chamfer = form.read(points, None).unwrap();
        assert_eq!(chamfer.shape, "round");
        assert_eq!(chamfer.distances_mm, [12.0, 8.5]);
        // Only an end that runs out has a length.
        assert_eq!(
            chamfer.ends,
            [("bevelled".into(), 30.0), ("straight".into(), 0.0)]
        );
        assert_eq!(
            EdgeForm::from(&chamfer).read(points, None).unwrap(),
            chamfer
        );
        form.distances[0] = "0".into();
        assert!(form.read(points, None).unwrap_err().contains("Distance X"));
    }

    #[test]
    fn a_many_part_batch_undoes_as_one_step_until_something_else_changes() {
        use super::super::HistoryGroup;
        let Some(mut app) = super::super::tests::headless() else {
            return;
        };
        let at = app.reloads;
        app.history_group = Some(HistoryGroup {
            count: 3,
            undo: true,
            at,
        });
        app.step_history(true);
        // The three revisions go back together; the next step of the group is their redo.
        assert_eq!(
            app.history_group,
            Some(HistoryGroup {
                count: 3,
                undo: false,
                at: at + 1,
            })
        );
        assert!(app.edit_job.is_some());
        // Once anything else reloaded the model the group is stale: one revision per step.
        app.edit_job = None;
        app.editor.finish();
        app.reloads += 2;
        app.step_history(false);
        assert_eq!(app.history_group.map(|g| g.undo), Some(false));
        assert_eq!(app.history_group.map(|g| g.at), Some(at + 1));
    }

    #[test]
    fn picked_points_name_the_cutting_plane() {
        // A split line drawn across a beam in an elevation (looking along +Y) is a plane
        // across the beam; a line along the sight names none.
        let n = line_normal([1500.0, 0.0, 0.0], [1500.0, 0.0, 300.0], [0.0, 1.0, 0.0]).unwrap();
        assert!((n[0].abs() - 1.0).abs() < 1e-12);
        assert!(line_normal([0.0; 3], [0.0, 50.0, 0.0], [0.0, 1.0, 0.0]).is_none());
        // The preview square of a face plane lies in it, around the picked point.
        for normal in [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.6, 0.0, 0.8]] {
            let quad = plane_preview([100.0, 200.0, 300.0], normal).unwrap();
            for p in quad {
                let d = sub(p, [100.0, 200.0, 300.0]);
                assert!(dot(d, normal).abs() < 1e-9, "{normal:?}");
                assert!((dot(d, d).sqrt() - 600.0 * 2f64.sqrt()).abs() < 1e-6);
            }
        }
        assert!(plane_preview([0.0; 3], [0.0; 3]).is_none());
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
