// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A10 bent plates: fold and roll operation records and their certified bodies.
//!
//! The authored contour of a bent plate is its developed mid-surface outline (the unfold) in
//! the element-local plane `z = 0`; the plate carries bend operation records (A-2) that say how
//! the mid-surface leaves the plane. Bending about the mid-surface preserves the development,
//! so the unfolded outline is the authored contour and the analytic volume stays
//! `outline area x thickness`: one bend's annular-sector cross-section area is
//! `|angle| x thickness x (radius + thickness / 2)`, exactly the thickness times the developed
//! length the bend consumes.
//!
//! The body is one G13 ruled loft of the derived cross-section and its translation along the
//! fold-line or roll-axis direction, so a constant cross-section along that direction is a
//! precondition:
//!
//! * **Fold** records bend the sheet about lines parallel to one side pair of a rectangular
//!   blank. Several parallel folds are allowed; their bend regions (developed length
//!   `radius x |angle|` about the fold line) must fit the blank and must not overlap.
//! * A **roll** record rolls the sheet about the axis line into a cylinder section (a
//!   rectangular blank; the wrap angle follows from the developed length) or, with a second
//!   radius, into a cone section (the blank is the developed annular sector about the axis
//!   start, whose arc centre is the cone apex projection; the axis lies in the blank plane).
//!   The wrap angle stays below a full turn: the sealed body is a genus-0 shell.
//!
//! Both forms refuse corner treatments, cuts and a thickness side: the unfold is the
//! mid-surface, so nothing of the flat-plate evaluation applies. The bend arcs are faceted to
//! at most [`ARC_CHORD_DEVIATION_MM`] and the kept deviation is reported as
//! `arc_deviation_mm`; the bent quantities are those of the faceted body.
//!
//! # Holes of the developed blank
//!
//! A hole of a folded plate is a hole of the developed blank (the maintainer's direction on
//! upstream #769 item 6a: cut the flat, then bend; no boolean on the curved body). The
//! plate's ordinary A04 hole records are authored on the blank, and the replay cuts each one
//! normal to the flat run of the fold that contains it, through the run's two broad faces
//! ([`crate::kernel::strip_hole`]). A record outside every flat run (in a bend region or
//! over a blank edge) refuses, and a rolled plate has no flat run to cut.
//!
//! [`cut_by_pass`] is the bolt-workflow shape of the same cut: a round pass with a start
//! point, a unit direction and a penetration depth cuts every flat run its axis runs right
//! through, one hole per run, centred where the axis crosses the run's mid-surface. A local
//! pass cuts one run; a deeper pass may reach several.

use crate::engine::command::{AuthoredPlate, PlateBody};
use crate::kernel::ruled::{Loft, LoftFailure, LoftResult, MAX_LOFT_VERTICES, RuledContour};
use crate::kernel::strip_hole::{StripHole, strip_through_holes};
use crate::model::command::{
    BendPlate, BendRecord, BendSpec, CutByPass, HoleKind, HoleRecord, HoleSpec, MAX_BENDS,
    MAX_HOLES, derived_op_id,
};
use beamcraft_engine::footprint::Footprint;
use beamcraft_engine::solid::SolidMesh;
use beamcraft_geom::{Point3, Vec3};
use beamcraft_kernel::ops::diagnostic::{OpCode, OpFailure};
use beamcraft_kernel::profile::Point2;
use beamcraft_model::command::CommandError;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::OpId;

/// The largest chord deviation a faceted bend arc keeps (the round-hole rule of F06 A-2 D-2).
pub const ARC_CHORD_DEVIATION_MM: f64 = 0.05;

/// Absolute tolerance in millimetres for authored blank coordinates: a rectangle's corners and
/// a sector's arcs are recognized within this band, far below fabrication precision and far
/// above the rounding of authored decimal input.
const BLANK_EPSILON_MM: f64 = 1e-6;

/// Points closer than this to their predecessor are the same vertex: tangent junctions are
/// computed through different formulas for the flat and the arc offsets and must not become
/// zero-length backtracking edges.
const DEDUPE_EPSILON_MM: f64 = 1e-9;

/// Vertex budget of one loft contour (two rings share the F06 mesh cap of 4096).
const CONTOUR_VERTEX_BUDGET: usize = (MAX_LOFT_VERTICES / 2) as usize;

/// A full turn, the wrap angle a sealed genus-0 roll stays below.
const FULL_TURN_RAD: f64 = core::f64::consts::TAU;

fn refused(field: &'static str, message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::UnsupportedGeometry, field, message)
}

fn invalid(message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::InvalidArgument, "bend", message)
}

fn limited(message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::LimitExceeded, "bend", message).with_rule("DV-LIM-001")
}

/// Maps a loft refusal onto the bend command surface; the codes keep their F04 meaning and the
/// message names the stage that refused the derived body.
fn map_loft(failure: &LoftFailure) -> CommandError {
    use beamcraft_kernel::ops::OpDefect;
    let message = match failure {
        LoftFailure::Contour(_) => "the bent cross-section was refused",
        LoftFailure::Profile(_) => "the bent cross-section is not a valid simple outline",
        LoftFailure::Body(f) => match f.defect {
            OpDefect::SectionPinched | OpDefect::SectionNotAdmissible | OpDefect::SectionOpen => {
                "the bent cross-section pinches or does not close"
            }
            OpDefect::ResultDegenerate => "the bent plate body is degenerate",
            OpDefect::ResultOverlapping => "the bent plate body meets itself",
            OpDefect::ResultTopology | OpDefect::ResultShells => {
                "the bent plate body is not one closed shell"
            }
            OpDefect::ResultVolume => "the bent plate volume failed its analytic self-check",
            _ => "the bent plate body failed certification",
        },
    };
    CommandError::new(failure.f04_code(), "bend", message)
}

/// Everything one accepted `BendPlate` produces for the adapter.
#[derive(Debug, Clone, PartialEq)]
pub struct BendOutcome {
    /// The target's authored state with the record appended.
    pub authored: AuthoredPlate,
    /// Declared read and write sets.
    pub footprint: Footprint,
    /// Digest of the typed arguments, for replay and reuse decisions.
    pub fingerprint: ContentDigest,
}

/// Applies `BendPlate` to the target's authored state in memory. Nothing is evaluated here;
/// the adapter re-evaluates the body and refuses the whole command if the replay does.
///
/// A hole record a bolt group generated (A14.4) stays with its group: the group regenerates
/// its holes on the flat plate it listed and cannot serve a folded one, so the fold refuses
/// with the dependency conflict of an owned record until the group gives its holes up.
pub fn bend_plate(
    command: &BendPlate,
    plate: Option<&AuthoredPlate>,
    operation_used: &dyn Fn(&OpId) -> bool,
) -> Result<BendOutcome, CommandError> {
    command.validate_arguments()?;
    let Some(authored) = plate else {
        return Err(refused("target_id", "bends apply to plates only"));
    };
    if authored.id != command.target_id {
        return Err(CommandError::new(
            ErrorCode::NotFound,
            "target_id",
            "no such plate",
        ));
    }
    if operation_used(&command.operation_id) {
        return Err(CommandError::new(
            ErrorCode::DuplicateId,
            "operation_id",
            "operation id already names a record of the project",
        ));
    }
    if authored.bends.len() >= MAX_BENDS {
        return Err(limited("the plate already carries the bend record cap"));
    }
    if authored
        .hole_records
        .iter()
        .any(|record| record.owner.is_some())
    {
        return Err(CommandError::new(
            ErrorCode::DependencyConflict,
            "target_id",
            "the plate carries holes generated by a bolt group; the group must give them up \
             before it is folded",
        )
        .with_rule("DV-REL-009"));
    }
    let rolling = matches!(command.spec, BendSpec::Roll { .. });
    let rolled = authored
        .bends
        .iter()
        .any(|r| matches!(r.spec, BendSpec::Roll { .. }));
    if rolled || (rolling && !authored.bends.is_empty()) {
        return Err(refused(
            "bend",
            "a rolled plate carries exactly one bend record and no fold",
        ));
    }
    let mut next = authored.clone();
    next.bends.push(BendRecord {
        operation_id: command.operation_id,
        spec: command.spec,
    });
    Ok(BendOutcome {
        footprint: Footprint::for_update(command.target_id, false, false, true, false, None)?,
        fingerprint: command.content_fingerprint()?,
        authored: next,
    })
}

/// Admits the authored state of a bent plate and builds its shape before any hole: the
/// flat-plate operations stay unsupported on it (corner treatments, the deprecated
/// create-authored holes, cuts and a thickness side), the blank must lie in `z = 0` and wind
/// counter-clockwise, and the committed bend records are re-admitted.
fn bent_shape(authored: &AuthoredPlate) -> Result<Bent, CommandError> {
    if !authored.corners.is_empty() {
        return Err(refused(
            "bend",
            "corner treatments on a bent plate are not evaluated",
        ));
    }
    if !authored.holes_mm.is_empty() {
        return Err(refused(
            "hole",
            "the create-authored holes of the A04 pilot are not evaluated on a bent plate",
        ));
    }
    // Only a hole record is served on a bent plate: the plane, polygon and part cuts stay
    // unsupported, so no general cut is admitted on a folded body.
    if !authored.cuts.is_empty()
        || authored
            .hole_records
            .iter()
            .any(|record| record.kind != HoleKind::Hole)
    {
        return Err(refused("bend", "cuts on a bent plate are not evaluated"));
    }
    if authored.thickness_side.is_some() {
        return Err(refused(
            "bend",
            "a bent plate unfolds about the mid-surface; a thickness side is not evaluated",
        ));
    }
    if authored.contour_points_mm.iter().any(|p| p[2] != 0.0) {
        return Err(refused(
            "contour_points_mm",
            "the developed blank of a bent plate lies in the plane z = 0",
        ));
    }
    // The flat paths refuse a clockwise contour in the G05 admission and the analytic volume
    // is the shoelace area's sign included: a bent plate refuses it too, before the body.
    let area = shoelace(&authored.contour_points_mm);
    if !area.is_finite() || area <= 0.0 {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "contour_points_mm",
            "contour winding is clockwise or the contour is degenerate",
        ));
    }
    let mut folds: Vec<&BendSpec> = Vec::new();
    let mut rolls: Vec<&BendSpec> = Vec::new();
    for record in &authored.bends {
        // A committed record is untrusted input at replay; its arguments are re-admitted here.
        record.validate()?;
        match &record.spec {
            BendSpec::Fold { .. } => folds.push(&record.spec),
            BendSpec::Roll { .. } => rolls.push(&record.spec),
        }
    }
    match (folds.is_empty(), rolls.is_empty()) {
        (false, true) => Ok(Bent::Folded(fold(authored, &folds)?)),
        (true, false) => {
            let Some(roll) = rolls.first().copied() else {
                return Err(refused("bend", "a roll record is required"));
            };
            let (loft, deviation) = roll_loft(authored, roll)?;
            Ok(Bent::Rolled(loft, deviation))
        }
        _ => Err(refused(
            "bend",
            "a rolled plate carries exactly one bend record and no fold",
        )),
    }
}

/// The certified mesh of a bent plate: its shape, with the hole records replayed over it. A
/// hole record is a hole of the developed blank; it must lie inside one flat run of a fold
/// and is cut normal to that run. A roll has no flat run to cut.
fn bent_solid(authored: &AuthoredPlate) -> Result<(SolidMesh, f64), CommandError> {
    match bent_shape(authored)? {
        Bent::Folded(folded) => {
            let solid = replay_strip_holes(&folded, authored.thickness_mm, &authored.hole_records)?;
            Ok((solid, folded.deviation))
        }
        Bent::Rolled(loft, deviation) => {
            if !authored.hole_records.is_empty() {
                return Err(refused(
                    "hole",
                    "a hole on a bent plate needs a flat run; a roll has none",
                ));
            }
            Ok((SolidMesh::from_operation(loft.op()), deviation))
        }
    }
}

/// Evaluates a plate that carries bend records. The caller routes here from
/// [`crate::engine::command::evaluate_plate`] because `bends` is not empty.
pub fn evaluate_bent(authored: &AuthoredPlate) -> Result<PlateBody, CommandError> {
    let (solid, deviation) = bent_solid(authored)?;
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for v in solid.vertices() {
        low[0] = low[0].min(v[0]);
        low[1] = low[1].min(v[1]);
        high[0] = high[0].max(v[0]);
        high[1] = high[1].max(v[1]);
    }
    Ok(PlateBody {
        result: None,
        solid,
        gross_volume_mm3: authored.thickness_mm * shoelace(&authored.contour_points_mm),
        width_mm: high[0] - low[0],
        length_mm: high[1] - low[1],
        thickness_mm: authored.thickness_mm,
        hole_count: authored.hole_records.len(),
        cut_applied: false,
        corner_treated: false,
        corner_offsets: false,
        bent: true,
        outline_mm: authored
            .contour_points_mm
            .iter()
            .map(|p| [p[0], p[1]])
            .collect(),
        arc_deviation_mm: deviation,
    })
}

/// Shoelace area of a `z = 0` contour, the analytic unfolded area of the blank.
fn shoelace(points: &[[f64; 3]]) -> f64 {
    let mut total = 0.0;
    for i in 0..points.len() {
        let j = (i + 1) % points.len();
        let (a, b) = (
            points.get(i).copied().unwrap_or_default(),
            points.get(j).copied().unwrap_or_default(),
        );
        total += a[0] * b[1] - b[0] * a[1];
    }
    total / 2.0
}

/// The `(axis, cross)` unit frame of a bend line in the `z = 0` plane: `axis` along the line,
/// `cross` its left perpendicular, so `axis x cross = +Z`.
fn line_frame(a: [f64; 3], b: [f64; 3]) -> Result<([f64; 2], [f64; 2]), CommandError> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = (dx * dx + dy * dy).sqrt();
    if !len.is_finite() || len <= BLANK_EPSILON_MM {
        return Err(invalid("the bend line needs two distinct points"));
    }
    Ok(([dx / len, dy / len], [-dy / len, dx / len]))
}

/// The recognized blank of a fold set or a cylinder roll: a rectangle whose one side pair is
/// parallel to the bend direction. Returns the extents along the axis and across it.
fn rectangle_blank(
    points: &[[f64; 3]],
    axis: [f64; 2],
    cross: [f64; 2],
) -> Result<(f64, f64), CommandError> {
    let mut s = [f64::INFINITY, f64::NEG_INFINITY];
    let mut m = [f64::INFINITY, f64::NEG_INFINITY];
    for p in points {
        let (ps, pm) = (dot2(*p, axis), dot2(*p, cross));
        s[0] = s[0].min(ps);
        s[1] = s[1].max(ps);
        m[0] = m[0].min(pm);
        m[1] = m[1].max(pm);
    }
    let at = |v: f64, bound: f64| (v - bound).abs() <= BLANK_EPSILON_MM;
    for p in points {
        let (ps, pm) = (dot2(*p, axis), dot2(*p, cross));
        if !((at(ps, s[0]) || at(ps, s[1])) && (at(pm, m[0]) || at(pm, m[1]))) {
            return Err(refused(
                "contour_points_mm",
                "the blank of a bent plate must be a rectangle with one side pair parallel to the bend line",
            ));
        }
    }
    let (along, across) = (s[1] - s[0], m[1] - m[0]);
    if along <= BLANK_EPSILON_MM || across <= BLANK_EPSILON_MM {
        return Err(refused("contour_points_mm", "the blank has no extent"));
    }
    Ok((along, across))
}

fn dot2(p: [f64; 3], d: [f64; 2]) -> f64 {
    p[0] * d[0] + p[1] * d[1]
}

/// One element of the developed mid-line: a flat run or a true arc of the mid-surface.
enum Elem {
    /// A straight run from `p0` to `p1`.
    Flat { p0: [f64; 2], p1: [f64; 2] },
    /// A circular arc of the mid-surface, `sweep` signed (positive turns left).
    Arc {
        centre: [f64; 2],
        radius: f64,
        start: f64,
        sweep: f64,
    },
}

/// Facet segments of one arc: at most [`ARC_CHORD_DEVIATION_MM`] sagitta, at least two
/// segments, the rule of the round hole and A12.2 corner arcs.
fn facet_segments(radius: f64, sweep: f64) -> usize {
    if radius <= ARC_CHORD_DEVIATION_MM {
        return 2;
    }
    let step = 2.0 * (1.0 - ARC_CHORD_DEVIATION_MM / radius).acos();
    ((sweep / step).ceil() as usize).max(2)
}

/// Pushes a point unless it repeats the last one within the dedupe tolerance.
fn push_point(out: &mut Vec<[f64; 2]>, p: [f64; 2]) {
    if let Some(last) = out.last() {
        let (dx, dy) = (p[0] - last[0], p[1] - last[1]);
        if (dx * dx + dy * dy).sqrt() <= DEDUPE_EPSILON_MM {
            return;
        }
    }
    out.push(p);
}

/// Arc points from `start` over `sweep` (signed) in `segments` chords at `radius`.
fn arc_points(
    centre: [f64; 2],
    radius: f64,
    start: f64,
    sweep: f64,
    segments: usize,
) -> Vec<[f64; 2]> {
    let mut out = Vec::with_capacity(segments + 1);
    for k in 0..=segments {
        let angle = start + sweep * (k as f64) / (segments as f64);
        let (sin, cos) = angle.sin_cos();
        out.push([centre[0] + radius * cos, centre[1] + radius * sin]);
    }
    out
}

/// The unit normal on the right of the flat `p0 -> p1`: the direction the cross-section's
/// right offset takes, and the one the left offset takes negated.
fn flat_normal(p0: [f64; 2], p1: [f64; 2]) -> [f64; 2] {
    let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
    let len = (dx * dx + dy * dy).sqrt();
    [dy / len, -dx / len]
}

/// The point `p` moved `half` along `normal`, and moved `half` against it.
fn flat_offsets(p: [f64; 2], normal: [f64; 2], half: f64) -> ([f64; 2], [f64; 2]) {
    (
        [p[0] + normal[0] * half, p[1] + normal[1] * half],
        [p[0] - normal[0] * half, p[1] - normal[1] * half],
    )
}

/// Builds the closed counter-clockwise cross-section of the sheet from its mid-line elements:
/// the right offset walked forward, the end cut, the left offset walked backward and the start
/// cut. Returns the polygon and the largest chord deviation any faceted arc keeps.
fn assemble_section(
    elems: &[Elem],
    thickness_mm: f64,
) -> Result<(Vec<[f64; 2]>, f64), CommandError> {
    let half = thickness_mm / 2.0;
    let mut right: Vec<[f64; 2]> = Vec::new();
    let mut left: Vec<[f64; 2]> = Vec::new();
    let mut deviation = 0.0_f64;
    let mut budget = CONTOUR_VERTEX_BUDGET;
    for elem in elems {
        match *elem {
            Elem::Flat { p0, p1 } => {
                let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
                let len = (dx * dx + dy * dy).sqrt();
                if !len.is_finite() || len < DEDUPE_EPSILON_MM {
                    continue;
                }
                let normal = flat_normal(p0, p1);
                let (r0, l0) = flat_offsets(p0, normal, half);
                let (r1, l1) = flat_offsets(p1, normal, half);
                push_point(&mut right, r0);
                push_point(&mut right, r1);
                push_point(&mut left, l0);
                push_point(&mut left, l1);
                budget = budget.checked_sub(2).ok_or_else(|| {
                    limited("the bent cross-section needs more points than the loft budget")
                })?;
            }
            Elem::Arc {
                centre,
                radius,
                start,
                sweep,
            } => {
                // The offset on the centre side keeps `radius - t/2`, the far side
                // `radius + t/2`; the larger of the two governs the facet count.
                let (left_radius, right_radius) = if sweep > 0.0 {
                    (radius - half, radius + half)
                } else {
                    (radius + half, radius - half)
                };
                if left_radius <= 0.0 || right_radius <= 0.0 {
                    return Err(refused(
                        "bend",
                        "the sheet does not fit inside its own bend radius",
                    ));
                }
                let segments = facet_segments(left_radius.max(right_radius), sweep.abs());
                budget = budget.checked_sub(2 * (segments + 1)).ok_or_else(|| {
                    limited("the bent cross-section needs more points than the loft budget")
                })?;
                deviation = deviation.max(
                    left_radius.max(right_radius)
                        * (1.0 - (sweep.abs() / (2.0 * segments as f64)).cos()),
                );
                for p in arc_points(centre, right_radius, start, sweep, segments) {
                    push_point(&mut right, p);
                }
                for p in arc_points(centre, left_radius, start, sweep, segments) {
                    push_point(&mut left, p);
                }
            }
        }
    }
    if right.len() < 2 || left.len() < 2 {
        return Err(refused("bend", "the bent cross-section is empty"));
    }
    let mut points = right;
    let Some(end) = left.last().copied() else {
        return Err(refused("bend", "the bent cross-section is empty"));
    };
    points.push(end);
    let interior = left.len() - 1;
    points.extend(left.drain(..interior).rev());
    if points.len() < 3 {
        return Err(refused("bend", "the bent cross-section is degenerate"));
    }
    Ok((points, deviation))
}

/// Places a cross-section polygon as a loft contour in the element-local frame: the section's
/// `x` runs along `x_axis`, its `y` along `y_axis`, both anchored at `origin`.
fn contour_of(
    origin: [f64; 3],
    x_axis: [f64; 3],
    y_axis: [f64; 3],
    points: &[[f64; 2]],
) -> Result<RuledContour, CommandError> {
    let vx = Vec3::new(x_axis[0], x_axis[1], x_axis[2]).map_err(|_| non_finite_bend())?;
    let vy = Vec3::new(y_axis[0], y_axis[1], y_axis[2]).map_err(|_| non_finite_bend())?;
    let at = Point3::try_new(origin[0], origin[1], origin[2]).map_err(|_| non_finite_bend())?;
    let mut flat = Vec::with_capacity(points.len());
    for p in points {
        flat.push(Point2::new(p[0], p[1]));
    }
    RuledContour::polygon(at, vx, vy, flat).map_err(|_| non_finite_bend())
}

fn non_finite_bend() -> CommandError {
    CommandError::new(ErrorCode::NonFiniteNumber, "bend", "value is not finite")
        .with_rule("DV-ATTR-003")
}

/// Seals the loft of a derived cross-section and its translation along the body axis. The
/// section's `x` runs along the axis' left perpendicular `cross`, its `y` along `+Z`, so the
/// contour frame normal is the axis itself.
fn seal_loft(
    section: &[[f64; 2]],
    origin: [f64; 3],
    axis: [f64; 2],
    length_mm: f64,
) -> Result<LoftResult, CommandError> {
    let x_axis = [-axis[1], axis[0], 0.0];
    let y_axis = [0.0, 0.0, 1.0];
    let start = contour_of(origin, x_axis, y_axis, section)?;
    let end_origin = [
        origin[0] + axis[0] * length_mm,
        origin[1] + axis[1] * length_mm,
        origin[2],
    ];
    let end = contour_of(end_origin, x_axis, y_axis, section)?;
    loft(&Loft { start, end })
}

fn loft(input: &Loft) -> Result<LoftResult, CommandError> {
    crate::kernel::ruled::loft(input).map_err(|f| map_loft(&f))
}

/// The frame of a folded blank: the fold direction `axis`, its left perpendicular `cross`
/// (so `axis x cross = +Z`), the blank's extents `along` and `across`, and where the blank
/// starts along each.
#[derive(Debug, Clone, Copy)]
struct BlankFrame {
    axis: [f64; 2],
    cross: [f64; 2],
    along: f64,
    across: f64,
    s_min: f64,
    m_min: f64,
}

/// One flat run of the developed mid-line: the sheet between two bend regions, or between
/// the blank edge and one. `developed` is the run's range across the blank, measured from the
/// blank's cross minimum; `p0 -> p1` is its mid-line and `heading` its unit direction, both
/// in section coordinates.
struct FlatRun {
    developed: [f64; 2],
    p0: [f64; 2],
    p1: [f64; 2],
    heading: [f64; 2],
}

/// One bend region of the developed mid-line: an arc of the mid radius in section
/// coordinates, over `sweep` from `start`.
struct BendSpan {
    centre: [f64; 2],
    mid_radius: f64,
    start: f64,
    sweep: f64,
}

/// The isometric image of the developed blank through the folds: the mid-line elements the
/// cross-section is assembled from, and the runs and regions they come from.
struct FoldWalk {
    elems: Vec<Elem>,
    runs: Vec<FlatRun>,
    spans: Vec<BendSpan>,
}

/// The folded body of a plate with fold records, with what the holes on its flat runs read:
/// the sealed loft of the bent cross-section along the fold direction, and the frame, the
/// walk and the section it was derived from.
struct Folded {
    loft: LoftResult,
    deviation: f64,
    frame: BlankFrame,
    walk: FoldWalk,
    section: Vec<[f64; 2]>,
}

/// The bent shape of a plate before any hole: the folds of a rectangular blank, or the one
/// roll.
enum Bent {
    Folded(Folded),
    Rolled(LoftResult, f64),
}

/// The folds of one plate sorted across its blank: `(offset from the cross minimum, inner
/// radius, angle)`.
type BendPositions = Vec<(f64, f64, f64)>;

/// Admits the fold set and resolves the frame of the blank: the folds must be parallel, and
/// the frame runs along the first fold line from the blank's corner. Returns the bend
/// positions sorted across the blank.
fn fold_frame(
    authored: &AuthoredPlate,
    folds: &[&BendSpec],
) -> Result<(BlankFrame, BendPositions), CommandError> {
    let mut specs: Vec<([f64; 3], [f64; 3], f64, f64)> = Vec::with_capacity(folds.len());
    for spec in folds {
        if let BendSpec::Fold {
            a_mm,
            b_mm,
            radius_mm,
            angle_rad,
        } = **spec
        {
            specs.push((a_mm, b_mm, radius_mm, angle_rad));
        }
    }
    let (first_a, first_b) = match specs.first() {
        Some((a, b, _, _)) => (*a, *b),
        None => return Err(refused("bend", "a fold record is required")),
    };
    let (axis, cross) = line_frame(first_a, first_b)?;
    let (along, across) = rectangle_blank(&authored.contour_points_mm, axis, cross)?;
    // Every fold line is parallel to the first, at its own cross offset.
    let mut min_cross = f64::INFINITY;
    for p in &authored.contour_points_mm {
        min_cross = min_cross.min(dot2(*p, cross));
    }
    let mut positions: BendPositions = Vec::with_capacity(specs.len());
    for (a, b, radius, angle) in &specs {
        let (line_axis, _) = line_frame(*a, *b)?;
        let sine = (line_axis[0] * axis[1] - line_axis[1] * axis[0]).abs();
        if sine > 1e-9 || (dot2(*a, cross) - dot2(*b, cross)).abs() > BLANK_EPSILON_MM {
            return Err(refused("bend", "the folds of one plate must be parallel"));
        }
        positions.push((dot2(*a, cross) - min_cross, *radius, *angle));
    }
    positions.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(core::cmp::Ordering::Equal));
    Ok((
        BlankFrame {
            axis,
            cross,
            along,
            across,
            s_min: along_min(&authored.contour_points_mm, axis),
            m_min: min_cross,
        },
        positions,
    ))
}

/// Walks the developed mid-line: flats keep their developed lengths and each bend is one true
/// arc of the mid radius whose developed length is `mid radius x |angle|` about the fold
/// line. The bend regions must fit the blank and must not overlap.
fn walk_developed(
    across: f64,
    thickness: f64,
    positions: &BendPositions,
) -> Result<FoldWalk, CommandError> {
    let mut walk = FoldWalk {
        elems: Vec::new(),
        runs: Vec::new(),
        spans: Vec::new(),
    };
    let mut cursor = [0.0, 0.0];
    let mut heading = [1.0, 0.0];
    let mut developed = 0.0_f64;
    for (offset, radius, angle) in positions {
        let mid_radius = radius + thickness / 2.0;
        let half = mid_radius * angle.abs() / 2.0;
        let (region_start, region_end) = (offset - half, offset + half);
        if region_start <= BLANK_EPSILON_MM || region_end >= across - BLANK_EPSILON_MM {
            return Err(refused("bend", "a bend region does not fit the blank"));
        }
        if region_start < developed {
            return Err(refused("bend", "the bend regions overlap"));
        }
        let flat = region_start - developed;
        let far = [cursor[0] + heading[0] * flat, cursor[1] + heading[1] * flat];
        walk.elems.push(Elem::Flat {
            p0: cursor,
            p1: far,
        });
        walk.runs.push(FlatRun {
            developed: [developed, region_start],
            p0: cursor,
            p1: far,
            heading,
        });
        cursor = far;
        // Arc: the centre sits on the left of travel for a positive angle, on the right
        // otherwise; the sweep is the authored signed angle.
        let side = if *angle > 0.0 {
            [-heading[1], heading[0]]
        } else {
            [heading[1], -heading[0]]
        };
        let centre = [
            cursor[0] + side[0] * mid_radius,
            cursor[1] + side[1] * mid_radius,
        ];
        let start_angle = (cursor[1] - centre[1]).atan2(cursor[0] - centre[0]);
        walk.elems.push(Elem::Arc {
            centre,
            radius: mid_radius,
            start: start_angle,
            sweep: *angle,
        });
        walk.spans.push(BendSpan {
            centre,
            mid_radius,
            start: start_angle,
            sweep: *angle,
        });
        cursor = [
            centre[0] + mid_radius * (start_angle + angle).cos(),
            centre[1] + mid_radius * (start_angle + angle).sin(),
        ];
        let (sin, cos) = angle.sin_cos();
        heading = [
            heading[0] * cos - heading[1] * sin,
            heading[0] * sin + heading[1] * cos,
        ];
        developed = region_end;
    }
    let tail = across - developed;
    let far = [cursor[0] + heading[0] * tail, cursor[1] + heading[1] * tail];
    walk.elems.push(Elem::Flat {
        p0: cursor,
        p1: far,
    });
    walk.runs.push(FlatRun {
        developed: [developed, across],
        p0: cursor,
        p1: far,
        heading,
    });
    Ok(walk)
}

/// The folded body of a plate with fold records: the bent cross-section derived from the
/// rectangular blank and the folds, lofted along the fold direction.
///
/// The mid-line walk is the isometric image of the developed blank.
fn fold(authored: &AuthoredPlate, folds: &[&BendSpec]) -> Result<Folded, CommandError> {
    let (frame, positions) = fold_frame(authored, folds)?;
    let walk = walk_developed(frame.across, authored.thickness_mm, &positions)?;
    let (section, deviation) = assemble_section(&walk.elems, authored.thickness_mm)?;
    // The body axis is the fold direction, anchored at the blank's along-axis minimum and at
    // the blank's cross-axis minimum: the section's first coordinate runs along `cross` from
    // zero, so without the cross anchor the whole body lands past the far blank edge instead
    // of on the authored blank (issue 562 item 2).
    let origin = [
        frame.axis[0] * frame.s_min + frame.cross[0] * frame.m_min,
        frame.axis[1] * frame.s_min + frame.cross[1] * frame.m_min,
        0.0,
    ];
    let loft = seal_loft(&section, origin, frame.axis, frame.along)?;
    Ok(Folded {
        loft,
        deviation,
        frame,
        walk,
        section,
    })
}

/// A hole record of a bent plate lies inside no single flat run.
const HOLE_OFF_RUN: &str = "a hole on a bent plate must lie inside one flat portion, clear of the bend regions and the blank edges";

/// A hole record lies in a flat run but does not fit inside it.
const HOLE_UNFIT: &str = "a hole on a bent plate does not fit strictly inside one flat portion, \
                          clear of the bend regions, the blank edges and the other holes";

/// The wall faces of one flat run in the cross-section polygon: the edge that ends at the
/// run's far corner on its right and the edge that starts at the far corner on its left. The
/// corners are computed exactly as the section computed its own points.
fn run_walls(
    section: &[[f64; 2]],
    p0: [f64; 2],
    p1: [f64; 2],
    half: f64,
) -> Result<(usize, usize), CommandError> {
    let (far_right, far_left) = flat_offsets(p1, flat_normal(p0, p1), half);
    let count = section.len();
    let at = |corner: [f64; 2]| section.iter().position(|point| *point == corner);
    match (at(far_right), at(far_left)) {
        (Some(right), Some(left)) if count >= 3 => Ok(((right + count - 1) % count, left)),
        _ => Err(refused(
            "hole",
            "the flat portion of a hole is not a face of the bent body",
        )),
    }
}

/// Maps a refusal of the strip cut onto the hole record surface; the codes keep their F04
/// meaning and the message names the rule of a hole on the developed blank.
fn map_strip(failure: &OpFailure) -> CommandError {
    let (code, message) = match failure.code {
        OpCode::ContourInvalid | OpCode::UnsupportedContour => {
            (ErrorCode::InvalidArgument, HOLE_UNFIT)
        }
        other => (
            other.f04_code(),
            "the hole in the bent plate could not be cut",
        ),
    };
    CommandError::new(code, "hole", message)
}

/// Replays the hole records of a folded plate over its sealed loft, run by run: a record is a
/// hole of the developed blank, so every record lies in one flat run and is cut normal to
/// that run through both of its broad faces. The first record outside every run refuses.
fn replay_strip_holes(
    folded: &Folded,
    thickness: f64,
    records: &[HoleRecord],
) -> Result<SolidMesh, CommandError> {
    let frame = &folded.frame;
    // A point of the developed blank in the frame of the body: `s` from the blank's start
    // along the fold direction, `m` from its cross minimum.
    let developed = |p: [f64; 2]| {
        [
            p[0] * frame.axis[0] + p[1] * frame.axis[1] - frame.s_min,
            p[0] * frame.cross[0] + p[1] * frame.cross[1] - frame.m_min,
        ]
    };
    let mut placed: Vec<(usize, &HoleRecord)> = Vec::with_capacity(records.len());
    for record in records {
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for point in &record.polygon_mm {
            let m = developed(*point)[1];
            low = low.min(m);
            high = high.max(m);
        }
        let run = folded
            .walk
            .runs
            .iter()
            .position(|run| run.developed[0] <= low && high <= run.developed[1]);
        let Some(run) = run else {
            return Err(refused("hole", HOLE_OFF_RUN));
        };
        placed.push((run, record));
    }
    let origin = [
        frame.axis[0] * frame.s_min + frame.cross[0] * frame.m_min,
        frame.axis[1] * frame.s_min + frame.cross[1] * frame.m_min,
        0.0,
    ];
    let axis3 = [frame.axis[0], frame.axis[1], 0.0];
    let cross3 = [frame.cross[0], frame.cross[1], 0.0];
    let mut body = folded.loft.body().clone();
    let mut last: Option<beamcraft_kernel::ops::OpResult> = None;
    for (index, run) in folded.walk.runs.iter().enumerate() {
        let mut holes = Vec::new();
        for (at, record) in &placed {
            if *at != index {
                continue;
            }
            let ordinal = u16::try_from(record.ordinal)
                .ok()
                .filter(|ordinal| *ordinal <= 999)
                .ok_or_else(|| {
                    CommandError::new(
                        ErrorCode::LimitExceeded,
                        "hole.ordinal",
                        "hole ordinal capacity exhausted",
                    )
                })?;
            holes.push(StripHole {
                ordinal,
                polygon_mm: record.polygon_mm.iter().map(|p| developed(*p)).collect(),
            });
        }
        if holes.is_empty() {
            continue;
        }
        let (right, left) = run_walls(&folded.section, run.p0, run.p1, thickness / 2.0)?;
        let face_of = |wall: usize| {
            body.face_table()
                .iter()
                .position(|id| id == &format!("ruled:w{wall}"))
                .ok_or_else(|| refused("hole", "the flat portion of a hole left the bent body"))
        };
        let faces = (face_of(left)?, face_of(right)?);
        // `(u, v)` of the strip in the frame the hole records are authored in: `u` from the
        // blank's start along the fold direction, `v` the developed distance from the blank's
        // cross minimum.
        let heading3 = [
            cross3[0] * run.heading[0],
            cross3[1] * run.heading[0],
            run.heading[1],
        ];
        let from_start = run.p0[0] * run.heading[0] + run.p0[1] * run.heading[1];
        let project = move |p: [f64; 3]| {
            let d = [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];
            [
                d[0] * axis3[0] + d[1] * axis3[1] + d[2] * axis3[2],
                run.developed[0] + d[0] * heading3[0] + d[1] * heading3[1] + d[2] * heading3[2]
                    - from_start,
            ]
        };
        let extent = [0.0, frame.along, run.developed[0], run.developed[1]];
        let applied = strip_through_holes(&body, faces, project, extent, thickness, &holes)
            .map_err(|failure| map_strip(&failure))?;
        body = applied.body().clone();
        last = Some(applied);
    }
    Ok(match last {
        Some(applied) => SolidMesh::from_operation(&applied),
        None => SolidMesh::from_operation(folded.loft.op()),
    })
}

/// Why a directional pass is refused; each is the fixed message of a typed error.
const PASS_MISSES: &str = "the pass intersects no folded portion";
const PASS_BLIND: &str = "the pass must run right through every folded portion it meets: it \
                          starts or ends inside one";
const PASS_OFF_NORMAL: &str =
    "the pass is more than 60 degrees off the normal of a folded portion it meets";
const PASS_BEND: &str = "the pass crosses a bend region; only flat portions are cut";
const PASS_EDGE: &str = "the pass enters or leaves a folded portion through an edge of the \
                         blank; it must run right through every portion it meets";
const PASS_ALONG: &str = "the pass runs along a folded portion instead of crossing it";

/// A pass whose direction is this close to the plane of a run is parallel to it.
const PASS_PARALLEL: f64 = 1e-9;

/// One portion a directional pass cuts: the flat run across the blank, the hole record it
/// takes and the centre of that hole on the developed blank.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PassHole {
    /// The flat run, counted from zero across the blank.
    pub portion: usize,
    /// Identity of the hole record.
    pub operation_id: OpId,
    /// The hole's centre on the developed blank, element-local millimetres.
    pub centre_mm: [f64; 2],
}

/// Everything one accepted `CutByPass` produces for the adapter.
#[derive(Debug, Clone, PartialEq)]
pub struct CutByPassOutcome {
    /// The target's authored state with the hole records appended.
    pub authored: AuthoredPlate,
    /// Declared read and write sets.
    pub footprint: Footprint,
    /// Digest of the typed arguments, for replay and reuse decisions.
    pub fingerprint: ContentDigest,
    /// The holes the pass cuts, in the order it meets their portions.
    pub holes: Vec<PassHole>,
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Narrows a parameter interval to where `value + slope * u` is not negative, or not
/// positive. An empty interval keeps a low end above its high end.
fn narrow(interval: [f64; 2], value: f64, slope: f64, at_least: bool) -> [f64; 2] {
    let (value, slope) = if at_least {
        (value, slope)
    } else {
        (-value, -slope)
    };
    if slope == 0.0 {
        return if value < 0.0 { [1.0, 0.0] } else { interval };
    }
    let root = -value / slope;
    if slope > 0.0 {
        [interval[0].max(root), interval[1]]
    } else {
        [interval[0], interval[1].min(root)]
    }
}

/// The parts of a parameter interval where `q0 + u * dq` stays within `half` of the circle of
/// `radius` about `centre`: the interval between its crossings of the outer circle, without
/// the open stretch inside the inner one. A point that does not move is in the band only
/// between the two circles. A piece is empty when its low end is above its high end.
fn in_band(
    interval: [f64; 2],
    q0: [f64; 2],
    dq: [f64; 2],
    centre: [f64; 2],
    radius: f64,
    half: f64,
) -> [[f64; 2]; 2] {
    let empty = [1.0, 0.0];
    let (ex, ey) = (q0[0] - centre[0], q0[1] - centre[1]);
    let (qq, eq, ee) = (
        dq[0] * dq[0] + dq[1] * dq[1],
        ex * dq[0] + ey * dq[1],
        ex * ex + ey * ey,
    );
    // The squared distance from the centre is `ee + 2 u eq + u^2 qq`.
    let crossings = |bound: f64| -> Option<[f64; 2]> {
        let discriminant = eq * eq - qq * (ee - bound);
        (qq > 0.0 && discriminant >= 0.0).then(|| {
            let root = discriminant.sqrt();
            [(-eq - root) / qq, (-eq + root) / qq]
        })
    };
    let outer = match crossings((radius + half) * (radius + half)) {
        Some([low, high]) => [interval[0].max(low), interval[1].min(high)],
        None if qq == 0.0 && ee <= (radius + half) * (radius + half) => interval,
        None => empty,
    };
    if outer[0] > outer[1] {
        return [empty, empty];
    }
    match crossings((radius - half) * (radius - half)) {
        Some([low, high]) => [
            [outer[0], outer[1].min(low)],
            [outer[0].max(high), outer[1]],
        ],
        // A pass with no step in the section plane stays at one point: inside the inner circle
        // it never reaches the material.
        None if qq == 0.0 && ee < (radius - half) * (radius - half) => [empty, empty],
        None => [outer, empty],
    }
}

/// Whether the pass meets the material of one bend region: somewhere over its length the
/// pass must lie over the blank's extent along the fold direction, between the two rays that
/// bound the arc, and within half the thickness of the arc's mid radius. Each condition
/// narrows the parameter interval of the pass; what remains is a meeting.
#[allow(clippy::too_many_arguments)]
fn meets_span(
    span: &BendSpan,
    start: [f64; 3],
    dir: [f64; 3],
    depth: f64,
    frame: &BlankFrame,
    half: f64,
    axis3: [f64; 3],
    cross3: [f64; 3],
) -> bool {
    let along = dot3(start, axis3);
    let step = dot3(dir, axis3);
    let mut interval = narrow([0.0, depth], along, step, true);
    interval = narrow(interval, frame.along - along, -step, true);
    if interval[0] > interval[1] {
        return false;
    }
    let (q0, dq) = ([dot3(start, cross3), start[2]], [dot3(dir, cross3), dir[2]]);
    let (sin, cos) = span.start.sin_cos();
    let (sin_end, cos_end) = (span.start + span.sweep).sin_cos();
    // The angle of a point over the arc stays between the two rays, on the side the sweep turns.
    let ray = |ray: [f64; 2]| {
        (
            ray[0] * (q0[1] - span.centre[1]) - ray[1] * (q0[0] - span.centre[0]),
            ray[0] * dq[1] - ray[1] * dq[0],
        )
    };
    let (value, slope) = ray([cos, sin]);
    interval = narrow(interval, value, slope, span.sweep > 0.0);
    let (value, slope) = ray([cos_end, sin_end]);
    interval = narrow(interval, value, slope, span.sweep < 0.0);
    if interval[0] > interval[1] {
        return false;
    }
    in_band(interval, q0, dq, span.centre, span.mid_radius, half)
        .iter()
        .any(|piece| piece[0] <= piece[1])
}

/// Decides the flat runs a directional pass cuts. A run is cut when the pass axis crosses
/// the run's mid-surface inside the run, reaches that crossing over `[0, depth]`, and runs
/// right through the thickness there: a pass that starts or ends inside the run, or meets it
/// more than 60 degrees off its normal (the bolt workflow's ceiling), refuses. The chord
/// the pass sweeps through the thickness is what meets the material, so it decides both ways:
/// the chord of a cut run must stay inside the run (it may not slip into a neighbouring bend
/// region or out through an edge of the blank), and a run whose mid-surface the axis crosses
/// outside the run still refuses when the part of that chord within the length of the pass lies
/// partly inside it. A pass that meets the material of a bend region refuses, and so does one
/// that runs along a run; a pass that meets nothing is an argument error. Returns the cut runs
/// with where the axis crosses each, as `(s, m)` of the developed blank, in the order the pass
/// meets them.
fn pass_holes(
    command: &CutByPass,
    folded: &Folded,
    thickness: f64,
) -> Result<Vec<(usize, [f64; 2])>, CommandError> {
    let frame = &folded.frame;
    let half = thickness / 2.0;
    let origin = [
        frame.axis[0] * frame.s_min + frame.cross[0] * frame.m_min,
        frame.axis[1] * frame.s_min + frame.cross[1] * frame.m_min,
        0.0,
    ];
    let axis3 = [frame.axis[0], frame.axis[1], 0.0];
    let cross3 = [frame.cross[0], frame.cross[1], 0.0];
    let (dir, depth) = (command.direction, command.depth_mm);
    let start = [
        command.point_mm[0] - origin[0],
        command.point_mm[1] - origin[1],
        command.point_mm[2] - origin[2],
    ];
    let far = [
        start[0] + dir[0] * depth,
        start[1] + dir[1] * depth,
        start[2] + dir[2] * depth,
    ];
    let mut cuts: Vec<(f64, usize, [f64; 2])> = Vec::new();
    let mut along = false;
    let mut edge = false;
    let run_count = folded.walk.runs.len();
    for (index, run) in folded.walk.runs.iter().enumerate() {
        if run.developed[1] - run.developed[0] <= BLANK_EPSILON_MM {
            continue;
        }
        let normal = [-run.heading[1], run.heading[0]];
        let normal3 = [cross3[0] * normal[0], cross3[1] * normal[0], normal[1]];
        let travel3 = [
            cross3[0] * run.heading[0],
            cross3[1] * run.heading[0],
            run.heading[1],
        ];
        // A point of the blank over this run, as `(s, m)`: `s` from the blank's start along
        // the fold direction, `m` the developed distance from its cross minimum.
        let place = |at: [f64; 3]| {
            [
                dot3(at, axis3),
                run.developed[0] + dot3(at, travel3)
                    - (run.p0[0] * run.heading[0] + run.p0[1] * run.heading[1]),
            ]
        };
        let cosine = dot3(dir, normal3);
        let over = dot3(start, normal3) - (run.p0[0] * normal[0] + run.p0[1] * normal[1]);
        if cosine.abs() < PASS_PARALLEL {
            // Parallel to the run: inside its thickness band the pass runs in the sheet.
            if over.abs() <= half + BLANK_EPSILON_MM {
                let (first, last) = (place(start), place(far));
                let meets = |a: f64, b: f64, low: f64, high: f64| a.min(b) < high && a.max(b) > low;
                if meets(first[0], last[0], 0.0, frame.along)
                    && meets(first[1], last[1], run.developed[0], run.developed[1])
                {
                    along = true;
                }
            }
            continue;
        }
        // Where the axis crosses the mid-surface, and the chord it sweeps through the
        // thickness there, both on the rectangle of the run as `(s, m)`.
        let reach = -over / cosine;
        let band = half / cosine.abs();
        let on_run = |at: f64| {
            place([
                start[0] + dir[0] * at,
                start[1] + dir[1] * at,
                start[2] + dir[2] * at,
            ])
        };
        let [s, m] = on_run(reach);
        // The chord as far as the pass reaches: beyond either end of the pass it meets nothing.
        let (near_chord, far_chord) = (
            on_run((reach - band).max(0.0)),
            on_run((reach + band).min(depth)),
        );
        let across = (
            near_chord[0].min(far_chord[0]),
            near_chord[0].max(far_chord[0]),
        );
        let up = (
            near_chord[1].min(far_chord[1]),
            near_chord[1].max(far_chord[1]),
        );
        let eps = BLANK_EPSILON_MM;
        // The chord's footprint on the rectangle of the run: inside it, or overlapping it.
        let within = across.0 > -eps
            && across.1 < frame.along + eps
            && up.0 > run.developed[0] - eps
            && up.1 < run.developed[1] + eps;
        let overlaps = across.1 > eps
            && across.0 < frame.along - eps
            && up.1 > run.developed[0] + eps
            && up.0 < run.developed[1] - eps;
        // Whether the chord lies within the length of the pass.
        let reached = reach + band >= -eps && reach - band <= depth + eps;
        if !(s > 0.0 && s < frame.along && m > run.developed[0] && m < run.developed[1]) {
            // The crossing lies outside the run, but the chord through the thickness can still
            // lie partly inside it: the pass then enters or leaves this portion through one of
            // its edges and removes material there that no hole accounts for.
            if reached && overlaps {
                edge = true;
            }
            continue;
        }
        if !reached {
            continue;
        }
        if reach - band < -eps || reach + band > depth + eps {
            return Err(refused("depth_mm", PASS_BLIND));
        }
        if cosine.abs() < crate::engine::bolt::MIN_HOLE_AXIS_COSINE {
            return Err(refused("direction", PASS_OFF_NORMAL));
        }
        if !within {
            // The chord leaves the run it cuts through an edge: into the bend region on the
            // other side, or through a free edge of the blank.
            let into_bend = (up.0 < run.developed[0] - eps && index > 0)
                || (up.1 > run.developed[1] + eps && index + 1 < run_count);
            return Err(refused(
                "point_mm",
                if into_bend { PASS_BEND } else { PASS_EDGE },
            ));
        }
        cuts.push((reach, index, [s, m]));
    }
    if folded
        .walk
        .spans
        .iter()
        .any(|span| meets_span(span, start, dir, depth, frame, half, axis3, cross3))
    {
        return Err(refused("point_mm", PASS_BEND));
    }
    if edge {
        return Err(refused("point_mm", PASS_EDGE));
    }
    if cuts.is_empty() {
        if along {
            return Err(refused("direction", PASS_ALONG));
        }
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "point_mm",
            PASS_MISSES,
        ));
    }
    cuts.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(core::cmp::Ordering::Equal));
    Ok(cuts
        .into_iter()
        .map(|(_, index, [s, m])| {
            (
                index,
                [
                    origin[0] + s * frame.axis[0] + m * frame.cross[0],
                    origin[1] + s * frame.axis[1] + m * frame.cross[1],
                ],
            )
        })
        .collect())
}

/// Applies `CutByPass` to the folded target's authored state in memory: decides the flat runs
/// the pass cuts, authors one round hole record per run on the developed blank (centred where
/// the axis crosses the run's mid-surface, cut normal to the run) and replays them, so a
/// hole that does not fit refuses the whole pass. The record of the first run keeps the
/// command's `operation_id`; each later one derives its identity from it. The ordinals count
/// on from `next_ordinal`, the target's persistent hole counter. Nothing is evaluated for the
/// adapter beyond that gate: it re-evaluates the body and refuses the whole command if the
/// replay does.
pub fn cut_by_pass(
    command: &CutByPass,
    plate: Option<&AuthoredPlate>,
    operation_used: &dyn Fn(&OpId) -> bool,
    next_ordinal: usize,
) -> Result<CutByPassOutcome, CommandError> {
    command.validate_arguments()?;
    let Some(authored) = plate else {
        return Err(refused("target_id", "a directional pass cuts plates only"));
    };
    if authored.id != command.target_id {
        return Err(CommandError::new(
            ErrorCode::NotFound,
            "target_id",
            "no such plate",
        ));
    }
    if authored.bends.is_empty() {
        return Err(refused(
            "target_id",
            "a directional pass cuts a folded plate; a flat plate takes add-hole",
        ));
    }
    let Bent::Folded(folded) = bent_shape(authored)? else {
        return Err(refused(
            "target_id",
            "a rolled plate has no flat portion to cut",
        ));
    };
    let cuts = pass_holes(command, &folded, authored.thickness_mm)?;
    if authored.hole_records.len() + cuts.len() > MAX_HOLES {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "hole",
            "more than 64 holes on one plate",
        )
        .with_rule("DV-LIM-001"));
    }
    let mut next = authored.clone();
    let mut holes = Vec::with_capacity(cuts.len());
    for (index, (portion, centre)) in cuts.into_iter().enumerate() {
        let id = if index == 0 {
            command.operation_id
        } else {
            derived_op_id(command.operation_id, index)?
        };
        if operation_used(&id) {
            return Err(CommandError::new(
                ErrorCode::DuplicateId,
                "operation_id",
                "operation id already names a record of the project",
            ));
        }
        let ordinal = next_ordinal
            .checked_add(index)
            .filter(|ordinal| *ordinal <= 999);
        let Some(ordinal) = ordinal else {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "hole.ordinal",
                "hole ordinal capacity exhausted",
            ));
        };
        next.hole_records.push(HoleRecord {
            operation_id: id,
            ordinal,
            polygon_mm: HoleSpec::Round {
                centre_mm: centre,
                diameter_mm: command.diameter_mm,
            }
            .polygon()?,
            kind: HoleKind::Hole,
            axis_direction_mm: [0.0, 0.0, 1.0],
            owner: None,
        });
        holes.push(PassHole {
            portion,
            operation_id: id,
            centre_mm: centre,
        });
    }
    bent_solid(&next).map_err(|error| {
        if error.field == "hole" {
            CommandError::new(error.code, "diameter_mm", error.message)
        } else {
            error
        }
    })?;
    Ok(CutByPassOutcome {
        footprint: Footprint::for_update(command.target_id, false, false, true, false, None)?,
        fingerprint: command.content_fingerprint()?,
        authored: next,
        holes,
    })
}

/// The rolled body of a plate with one roll record: a cylinder or cone section about the axis.
fn roll_loft(authored: &AuthoredPlate, spec: &BendSpec) -> Result<(LoftResult, f64), CommandError> {
    let (a, b, radius, radius_b) = match *spec {
        BendSpec::Roll {
            a_mm,
            b_mm,
            radius_mm,
            radius_b_mm,
        } => (a_mm, b_mm, radius_mm, radius_b_mm),
        BendSpec::Fold { .. } => return Err(refused("bend", "a roll record is required")),
    };
    let thickness = authored.thickness_mm;
    let (axis, cross) = line_frame(a, b)?;
    match radius_b {
        None => {
            let (along, across) = rectangle_blank(&authored.contour_points_mm, axis, cross)?;
            let mid_radius = radius + thickness / 2.0;
            let sweep = across / mid_radius;
            if !sweep.is_finite() || sweep >= FULL_TURN_RAD {
                return Err(refused("bend", "the roll reaches a full turn"));
            }
            let segments = facet_segments(radius + thickness, sweep);
            let section = sector_points(radius, radius + thickness, sweep, segments);
            // The section is centred on its own origin, so the loft origin anchors on the
            // authored axis line at the blank's along minimum: two records for the same axis
            // line publish the same body wherever their endpoints sit on the line, and the
            // body spans the blank along the axis.
            let shift = along_min(&authored.contour_points_mm, axis) - dot2(a, axis);
            let origin = [a[0] + axis[0] * shift, a[1] + axis[1] * shift, 0.0];
            let result = seal_loft(&section, origin, axis, along)?;
            let deviation = (radius + thickness) * (1.0 - (sweep / (2.0 * segments as f64)).cos());
            Ok((result, deviation))
        }
        Some(radius_b) => cone_loft(authored, a, b, axis, radius, radius_b, thickness),
    }
}

fn along_min(points: &[[f64; 3]], axis: [f64; 2]) -> f64 {
    let mut low = f64::INFINITY;
    for p in points {
        low = low.min(dot2(*p, axis));
    }
    low
}

/// The closed counter-clockwise annular sector over `[0, sweep]`: the outer arc forward, the
/// end cut in, the inner arc backward, the start cut out.
fn sector_points(r_inner: f64, r_outer: f64, sweep: f64, segments: usize) -> Vec<[f64; 2]> {
    let mut points: Vec<[f64; 2]> = Vec::with_capacity(2 * segments + 2);
    for p in arc_points([0.0, 0.0], r_outer, 0.0, sweep, segments) {
        push_point(&mut points, p);
    }
    for p in arc_points([0.0, 0.0], r_inner, sweep, -sweep, segments) {
        push_point(&mut points, p);
    }
    points
}

/// The cone section: the blank is the developed annular sector about the apex `a`, the axis
/// runs in the blank plane from `a` towards `b`, and the sheet's mid radii at the two end
/// sections are the authored `radius` and `radius_b`.
#[allow(clippy::too_many_arguments)]
fn cone_loft(
    authored: &AuthoredPlate,
    a: [f64; 3],
    b: [f64; 3],
    axis: [f64; 2],
    radius: f64,
    radius_b: f64,
    thickness: f64,
) -> Result<(LoftResult, f64), CommandError> {
    let points = &authored.contour_points_mm;
    // Every boundary point sits on one of the two developed arcs about the apex.
    let mut s_in = f64::INFINITY;
    let mut s_out = f64::NEG_INFINITY;
    let mut angles: Vec<f64> = Vec::with_capacity(points.len());
    for p in points {
        let (dx, dy) = (p[0] - a[0], p[1] - a[1]);
        let distance = (dx * dx + dy * dy).sqrt();
        s_in = s_in.min(distance);
        s_out = s_out.max(distance);
        angles.push(dy.atan2(dx));
    }
    if s_out - s_in <= BLANK_EPSILON_MM {
        return Err(refused(
            "contour_points_mm",
            "the developed sector of a cone roll has no radial extent",
        ));
    }
    let on_arc = |distance: f64| {
        (distance - s_in).abs() <= BLANK_EPSILON_MM || (distance - s_out).abs() <= BLANK_EPSILON_MM
    };
    let mut on_arcs_only = true;
    for p in points {
        let (dx, dy) = (p[0] - a[0], p[1] - a[1]);
        if !on_arc((dx * dx + dy * dy).sqrt()) {
            on_arcs_only = false;
        }
    }
    if !on_arcs_only {
        return Err(refused(
            "contour_points_mm",
            "the blank of a cone roll must be an annular sector about the roll axis start",
        ));
    }
    // Cone consistency: one common half-aperture from both radii, and the axial span agrees
    // with the slant span (slant squared = axial squared + radial step squared).
    let sin_a = radius / s_in;
    let sin_b = radius_b / s_out;
    if !(0.0 < sin_a && sin_a < 1.0) || (sin_a - sin_b).abs() > 1e-9 {
        return Err(refused("bend", "the roll radii do not share one cone apex"));
    }
    let sin_phi = sin_a;
    let cos_phi = (1.0 - sin_phi * sin_phi).sqrt();
    let axial = (b[0] - a[0]).hypot(b[1] - a[1]);
    let slant = s_out - s_in;
    let radial_step = radius_b - radius;
    let expected = slant * slant - radial_step * radial_step;
    if !cos_phi.is_finite()
        || cos_phi <= 0.0
        || (axial * axial - expected).abs() > 1e-6 * (1.0 + expected.abs())
    {
        return Err(refused(
            "bend",
            "the roll axis span disagrees with the developed sector",
        ));
    }
    // The developed angular extent: the complement of the largest gap about the apex. The
    // section carries the seam on its own +x direction, so the phase itself is not carried.
    angles.sort_by(|x, y| x.partial_cmp(y).unwrap_or(core::cmp::Ordering::Equal));
    let mut largest_gap = -1.0_f64;
    for k in 0..angles.len() {
        let next = angles.get((k + 1) % angles.len()).copied().unwrap_or(0.0);
        let current = angles.get(k).copied().unwrap_or(0.0);
        let gap = if k + 1 == angles.len() {
            next + FULL_TURN_RAD - current
        } else {
            next - current
        };
        if gap > largest_gap {
            largest_gap = gap;
        }
    }
    let sweep_developed = FULL_TURN_RAD - largest_gap;
    let sweep = sweep_developed / sin_phi;
    if sweep >= FULL_TURN_RAD {
        return Err(refused("bend", "the roll reaches a full turn"));
    }
    // The face radii of the two end sections; the inner faces must stay positive.
    let face = thickness / (2.0 * cos_phi);
    let (in_a, out_a) = (radius - face, radius + face);
    let (in_b, out_b) = (radius_b - face, radius_b + face);
    if in_a <= 0.0 || in_b <= 0.0 {
        return Err(refused("bend", "the sheet does not fit inside the cone"));
    }
    let segments = facet_segments(out_a.max(out_b), sweep);
    let section_a = sector_points(in_a, out_a, sweep, segments);
    let section_b = sector_points(in_b, out_b, sweep, segments);
    let x_axis = [-axis[1], axis[0], 0.0];
    let y_axis = [0.0, 0.0, 1.0];
    let start = contour_of([a[0], a[1], 0.0], x_axis, y_axis, &section_a)?;
    let end = contour_of([b[0], b[1], 0.0], x_axis, y_axis, &section_b)?;
    let result = loft(&Loft { start, end })?;
    let deviation = out_a.max(out_b) * (1.0 - (sweep / (2.0 * segments as f64)).cos());
    Ok((result, deviation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::command::PlateSide;
    use beamcraft_model::id::{ElementId, OpId};

    fn id(n: u8) -> ElementId {
        ElementId::parse(&format!("019a7bf0-0000-7000-8000-0000000000{n:02x}")).unwrap()
    }

    fn op(n: u8) -> OpId {
        OpId::parse(&format!("019a7bf0-0000-7000-8000-0000000000{n:02x}")).unwrap()
    }

    fn plate(contour: Vec<[f64; 3]>, thickness: f64) -> AuthoredPlate {
        AuthoredPlate {
            id: id(1),
            name: "Bent".into(),
            class: 0,
            contour_points_mm: contour,
            thickness_mm: thickness,
            thickness_side: None,
            corners: Vec::new(),
            placement: beamcraft_model::command::Placement {
                translation_mm: [0.0; 3],
                orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
            material: None,
            holes_mm: Vec::new(),
            hole_records: Vec::new(),
            cuts: Vec::new(),
            bends: Vec::new(),
        }
    }

    fn rectangle(along: f64, across: f64) -> Vec<[f64; 3]> {
        vec![
            [0.0, 0.0, 0.0],
            [along, 0.0, 0.0],
            [along, across, 0.0],
            [0.0, across, 0.0],
        ]
    }

    fn fold(m: f64, radius: f64, angle: f64) -> BendSpec {
        BendSpec::Fold {
            a_mm: [0.0, m, 0.0],
            b_mm: [100.0, m, 0.0],
            radius_mm: radius,
            angle_rad: angle,
        }
    }

    fn close(actual: f64, expected: f64, relative: f64) {
        assert!(
            (actual - expected).abs() <= relative * expected.abs(),
            "{actual} vs {expected}"
        );
    }

    /// A right-angle fold keeps the mid-surface invariance: the volume is the thickness times
    /// the developed blank area, the outline reports the unfold, and the deviation is kept and
    /// reported.
    #[test]
    fn a_right_angle_fold_reports_the_unfold_and_the_invariant_volume() {
        let developed = 100.0 + 9.0 * core::f64::consts::FRAC_PI_2;
        let mut authored = plate(rectangle(100.0, developed), 2.0);
        authored.bends = vec![BendRecord {
            operation_id: op(2),
            spec: fold(50.0, 8.0, core::f64::consts::FRAC_PI_2),
        }];
        let body = crate::engine::command::evaluate_plate(&authored).unwrap();
        assert_eq!(
            body.algorithm(),
            crate::engine::command::BENT_VOLUME_ALGORITHM
        );
        // The faceted bend arcs keep the chords inside, so the mesh volume sits a little below
        // the analytic value, bounded by the reported deviation.
        close(body.quantities().volume_mm3, 2.0 * 100.0 * developed, 2e-3);
        close(body.gross_volume_mm3, 2.0 * 100.0 * developed, 1e-9);
        close(body.width_mm, 100.0, 1e-9);
        // The section runs from the blank's cross minimum: the outer face of the bend reaches
        // `region start + outer radius` across.
        let extent = 50.0 - 9.0 * core::f64::consts::FRAC_PI_4 + 10.0;
        close(body.length_mm, extent, 1e-9);
        assert_eq!(body.outline_mm.len(), 4);
        assert!(body.arc_deviation_mm > 0.0 && body.arc_deviation_mm <= 0.05);
        assert!(!body.is_rectangular_box());
    }

    /// Two radii on the same developed blank bend the same volume out of it: the radii only
    /// redistribute the material.
    #[test]
    fn two_bend_radii_keep_the_same_volume_on_one_blank() {
        let mut thin = plate(rectangle(100.0, 200.0), 2.0);
        thin.bends = vec![BendRecord {
            operation_id: op(2),
            spec: fold(50.0, 8.0, core::f64::consts::FRAC_PI_2),
        }];
        let mut thick = plate(rectangle(100.0, 200.0), 2.0);
        thick.bends = vec![BendRecord {
            operation_id: op(3),
            spec: fold(100.0, 20.0, core::f64::consts::FRAC_PI_2),
        }];
        let thin_volume = crate::engine::command::evaluate_plate(&thin)
            .unwrap()
            .quantities()
            .volume_mm3;
        let thick_volume = crate::engine::command::evaluate_plate(&thick)
            .unwrap()
            .quantities()
            .volume_mm3;
        close(thin_volume, 40_000.0, 2e-3);
        close(thick_volume, 40_000.0, 2e-3);
    }

    /// A folded body sits on its authored blank: a blank far from the origin keeps the blank's
    /// own bounds, not a body shifted onto them (issue 562 item 2).
    #[test]
    fn a_folded_body_stays_on_its_authored_blank() {
        let (x0, y0, along, across) = (1000.0, 2000.0, 600.0, 400.0);
        let mut authored = plate(
            vec![
                [x0, y0, 0.0],
                [x0 + along, y0, 0.0],
                [x0 + along, y0 + across, 0.0],
                [x0, y0 + across, 0.0],
            ],
            6.0,
        );
        // One fold across the middle of the blank, parallel to the x axis.
        authored.bends = vec![BendRecord {
            operation_id: op(4),
            spec: BendSpec::Fold {
                a_mm: [x0, y0 + across / 2.0, 0.0],
                b_mm: [x0 + along, y0 + across / 2.0, 0.0],
                radius_mm: 20.0,
                angle_rad: core::f64::consts::FRAC_PI_2,
            },
        }];
        let body = crate::engine::command::evaluate_plate(&authored).unwrap();
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for v in body.solid.vertices() {
            low[0] = low[0].min(v[0]);
            low[1] = low[1].min(v[1]);
            high[0] = high[0].max(v[0]);
            high[1] = high[1].max(v[1]);
        }
        // The body spans the blank along the fold direction and starts at the blank's own
        // cross minimum; the folded tail rises out of the plane, so the cross extent ends at
        // the bend region's outer face, inside the blank.
        close(low[0], x0, 1e-9);
        close(high[0], x0 + along, 1e-9);
        close(low[1], y0, 1e-9);
        let mid_radius = 20.0 + 3.0;
        let extent = across / 2.0 - mid_radius * core::f64::consts::FRAC_PI_4 + 20.0 + 6.0;
        close(high[1], y0 + extent, 1e-9);
        assert!(high[1] < y0 + across);
    }

    /// A cylinder roll of a rectangular blank: the wrap angle follows from the developed
    /// length, and the volume is the thickness times the developed area.
    #[test]
    fn a_cylinder_roll_wraps_the_developed_length() {
        let mut authored = plate(rectangle(100.0, 20.0), 2.0);
        authored.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Roll {
                a_mm: [0.0, 0.0, 0.0],
                b_mm: [100.0, 0.0, 0.0],
                radius_mm: 8.0,
                radius_b_mm: None,
            },
        }];
        let body = crate::engine::command::evaluate_plate(&authored).unwrap();
        // The wrap's single arc is faceted to the deviation rule, so the mesh keeps its chords
        // inside the true cylinder section.
        close(body.quantities().volume_mm3, 2.0 * 20.0 * 100.0, 1.5e-2);
        close(body.width_mm, 100.0, 1e-9);
    }

    /// The cylinder ring stays centred on the authored axis line, not on the element origin:
    /// an axis offset across the blank translates the ring by that offset.
    #[test]
    fn a_cylinder_roll_centres_the_ring_on_the_authored_axis() {
        let mut authored = plate(rectangle(100.0, 20.0), 2.0);
        authored.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Roll {
                a_mm: [0.0, 500.0, 0.0],
                b_mm: [100.0, 500.0, 0.0],
                radius_mm: 8.0,
                radius_b_mm: None,
            },
        }];
        let body = crate::engine::command::evaluate_plate(&authored).unwrap();
        // The section is centred on the axis at the loft origin `a`, so the ring's vertices
        // sit within one outer radius of the axis line across, and along the axis the body
        // spans the blank.
        let mut cross_low = f64::INFINITY;
        let mut cross_high = f64::NEG_INFINITY;
        for v in body.solid.vertices() {
            cross_low = cross_low.min(v[1]);
            cross_high = cross_high.max(v[1]);
        }
        // The ring around (y = 500) reaches from 500 - 10 to 500 + 10; nothing else would put
        // the body there.
        assert!(
            cross_low > 480.0 && cross_high < 520.0,
            "{cross_low}..{cross_high}"
        );
        assert!(cross_low > 0.0, "the ring is not at the origin");
        close(body.width_mm, 100.0, 1e-9);
        // Two records for the same axis line publish the same body wherever their endpoints
        // sit on the line: the anchor is the line point at the blank's along minimum.
        let mut same_line = plate(rectangle(100.0, 20.0), 2.0);
        same_line.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Roll {
                a_mm: [50.0, 500.0, 0.0],
                b_mm: [150.0, 500.0, 0.0],
                radius_mm: 8.0,
                radius_b_mm: None,
            },
        }];
        let other = crate::engine::command::evaluate_plate(&same_line).unwrap();
        assert_eq!(other.solid.blob(), body.solid.blob());
    }

    /// A cone roll of a sector blank about the apex: the volume matches the band closed form,
    /// which the development alone gives to machine precision.
    #[test]
    fn a_cone_roll_matches_the_band_closed_form() {
        let sweep = 0.8_f64;
        let mut points: Vec<[f64; 3]> = Vec::new();
        for k in 0..=16u32 {
            let angle = sweep * f64::from(k) / 16.0;
            let (sin, cos) = angle.sin_cos();
            points.push([190.0 * cos, 190.0 * sin, 0.0]);
        }
        for k in (0..=16u32).rev() {
            let angle = sweep * f64::from(k) / 16.0;
            let (sin, cos) = angle.sin_cos();
            points.push([90.0 * cos, 90.0 * sin, 0.0]);
        }
        let mut authored = plate(points, 2.0);
        authored.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Roll {
                a_mm: [0.0, 0.0, 0.0],
                b_mm: [80.0, 0.0, 0.0],
                radius_mm: 54.0,
                radius_b_mm: Some(114.0),
            },
        }];
        let body = crate::engine::command::evaluate_plate(&authored).unwrap();
        close(body.quantities().volume_mm3, 22_400.0, 2e-3);
    }

    /// Every documented refusal keeps its code: the blank shape, the region fit, the mixed
    /// bend kinds, the flat-plate operations and the full-turn roll.
    #[test]
    fn unsupported_bends_are_refused_with_typed_errors() {
        let bend = |spec: BendSpec| BendRecord {
            operation_id: op(2),
            spec,
        };
        // The blank must be a rectangle with one side pair parallel to the fold line.
        let mut l_shape = plate(
            vec![
                [0.0, 0.0, 0.0],
                [100.0, 0.0, 0.0],
                [100.0, 60.0, 0.0],
                [40.0, 60.0, 0.0],
                [40.0, 114.0, 0.0],
                [0.0, 114.0, 0.0],
            ],
            2.0,
        );
        l_shape.bends = vec![bend(fold(50.0, 8.0, core::f64::consts::FRAC_PI_2))];
        let error = crate::engine::command::evaluate_plate(&l_shape).unwrap_err();
        assert_eq!(error.code, ErrorCode::UnsupportedGeometry);
        assert_eq!(error.field, "contour_points_mm");
        // The bend regions must fit the blank and must not overlap.
        let mut edge = plate(rectangle(100.0, 200.0), 2.0);
        edge.bends = vec![bend(fold(3.0, 8.0, core::f64::consts::FRAC_PI_2))];
        assert_eq!(
            crate::engine::command::evaluate_plate(&edge)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        let mut overlap = plate(rectangle(100.0, 200.0), 2.0);
        overlap.bends = vec![
            bend(fold(50.0, 8.0, core::f64::consts::FRAC_PI_2)),
            BendRecord {
                operation_id: op(3),
                spec: fold(52.0, 8.0, core::f64::consts::FRAC_PI_2),
            },
        ];
        assert_eq!(
            crate::engine::command::evaluate_plate(&overlap)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        // A thickness side, holes, treatments and cuts never combine with bends.
        let mut sided = plate(rectangle(100.0, 200.0), 2.0);
        sided.thickness_side = Some(PlateSide::Middle);
        sided.bends = vec![bend(fold(50.0, 8.0, core::f64::consts::FRAC_PI_2))];
        assert_eq!(
            crate::engine::command::evaluate_plate(&sided)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        let mut holed = plate(rectangle(100.0, 200.0), 2.0);
        holed.holes_mm = vec![vec![[10.0, 10.0], [20.0, 10.0], [15.0, 20.0]]];
        holed.bends = vec![bend(fold(50.0, 8.0, core::f64::consts::FRAC_PI_2))];
        assert_eq!(
            crate::engine::command::evaluate_plate(&holed)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        // A roll must stay below a full turn: a long blank wraps past the seam.
        let mut long = plate(rectangle(100.0, 60.0), 2.0);
        long.bends = vec![bend(BendSpec::Roll {
            a_mm: [0.0, 0.0, 0.0],
            b_mm: [100.0, 0.0, 0.0],
            radius_mm: 8.0,
            radius_b_mm: None,
        })];
        assert_eq!(
            crate::engine::command::evaluate_plate(&long)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        // Cone consistency: the two radii must share one apex ratio with the sector.
        let mut cone = plate(rectangle(100.0, 20.0), 2.0);
        cone.bends = vec![bend(BendSpec::Roll {
            a_mm: [0.0, 0.0, 0.0],
            b_mm: [80.0, 0.0, 0.0],
            radius_mm: 54.0,
            radius_b_mm: Some(114.0),
        })];
        assert_eq!(
            crate::engine::command::evaluate_plate(&cone)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        // A zero fold angle is refused at the argument level.
        let mut flat = plate(rectangle(100.0, 200.0), 2.0);
        flat.bends = vec![bend(fold(50.0, 8.0, 0.0))];
        assert_eq!(
            crate::engine::command::evaluate_plate(&flat)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // A clockwise blank publishes a negative analytic area: refused like the flat paths
        // refuse one.
        let mut clockwise = plate(
            vec![
                [0.0, 0.0, 0.0],
                [0.0, 200.0, 0.0],
                [100.0, 200.0, 0.0],
                [100.0, 0.0, 0.0],
            ],
            2.0,
        );
        clockwise.bends = vec![bend(fold(50.0, 8.0, core::f64::consts::FRAC_PI_2))];
        let error = crate::engine::command::evaluate_plate(&clockwise).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert_eq!(error.field, "contour_points_mm");
        // A cone whose two radii are equal is refused: it is a cylinder, and the stored
        // encoding keeps one radius for a cylinder, so it would wedge its own sector blank.
        let mut equal_radii = plate(rectangle(100.0, 20.0), 2.0);
        equal_radii.bends = vec![bend(BendSpec::Roll {
            a_mm: [0.0, 0.0, 0.0],
            b_mm: [80.0, 0.0, 0.0],
            radius_mm: 54.0,
            radius_b_mm: Some(54.0),
        })];
        assert_eq!(
            crate::engine::command::evaluate_plate(&equal_radii)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    /// The admission appends the record, declares the shape footprint, refuses a used or
    /// duplicated identity, the record cap and mixing a roll into an already bent plate.
    #[test]
    fn the_admission_appends_one_record_and_refuses_reuse() {
        let authored = plate(rectangle(100.0, 400.0), 2.0);
        let command = BendPlate {
            target_id: id(1),
            operation_id: op(2),
            spec: fold(20.0, 1.0, core::f64::consts::FRAC_PI_2),
        };
        let outcome = bend_plate(&command, Some(&authored), &|_| false).unwrap();
        assert_eq!(outcome.authored.bends.len(), 1);
        assert_eq!(outcome.fingerprint, command.content_fingerprint().unwrap());
        // A retry with the same identity under other content is a reuse.
        let error = bend_plate(
            &BendPlate {
                operation_id: op(2),
                spec: fold(30.0, 1.0, core::f64::consts::FRAC_PI_2),
                ..command
            },
            Some(&authored),
            &|id| *id == op(2),
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::DuplicateId);
        // A missing target plate is refused.
        assert_eq!(
            bend_plate(&command, None, &|_| false).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
        // The record cap binds at sixteen; a roll never joins a bent plate.
        let mut full = authored.clone();
        for k in 0..MAX_BENDS {
            full.bends.push(BendRecord {
                operation_id: op(2),
                spec: fold(20.0 + 10.0 * k as f64, 1.0, core::f64::consts::FRAC_PI_2),
            });
        }
        assert_eq!(
            bend_plate(&command, Some(&full), &|_| false)
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
        let mut rolled = plate(rectangle(100.0, 20.0), 2.0);
        rolled.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Roll {
                a_mm: [0.0, 0.0, 0.0],
                b_mm: [100.0, 0.0, 0.0],
                radius_mm: 8.0,
                radius_b_mm: None,
            },
        }];
        assert_eq!(
            bend_plate(
                &BendPlate {
                    target_id: id(1),
                    operation_id: op(3),
                    spec: fold(10.0, 1.0, core::f64::consts::FRAC_PI_2),
                },
                Some(&rolled),
                &|_| false
            )
            .unwrap_err()
            .code,
            ErrorCode::UnsupportedGeometry
        );
    }

    /// A hole a bolt group generated stays with the group (A14.4): the group regenerates its
    /// holes on the flat plate it listed and cannot serve a folded one, so the fold refuses
    /// with the dependency conflict of an owned record. Hand-placed, the same record folds.
    #[test]
    fn a_fold_refuses_while_a_bolt_group_owns_a_hole_of_the_plate() {
        let mut authored = plate(rectangle(100.0, 200.0), 2.0);
        authored.hole_records = vec![HoleRecord {
            owner: Some(id(7)),
            ..record(op(4), 0, [40.0, 20.0], 12.0)
        }];
        let command = BendPlate {
            target_id: id(1),
            operation_id: op(2),
            spec: fold(50.0, 8.0, core::f64::consts::FRAC_PI_2),
        };
        let error = bend_plate(&command, Some(&authored), &|_| false).unwrap_err();
        assert_eq!(error.code, ErrorCode::DependencyConflict);
        assert_eq!(error.rule_id, Some("DV-REL-009"));
        if let Some(first) = authored.hole_records.first_mut() {
            first.owner = None;
        }
        let outcome = bend_plate(&command, Some(&authored), &|_| false).unwrap();
        assert_eq!(outcome.authored.bends.len(), 1);
        // The hand-placed hole lies in the first run of the fold and is served there.
        let body = crate::engine::command::evaluate_plate(&outcome.authored).unwrap();
        assert_eq!(body.hole_count, 1);
    }

    /// The bent body reaches the viewport unchanged: the sealed loft passes the scene face
    /// table rules and builds a view snapshot.
    #[test]
    fn a_bent_plate_builds_a_view_snapshot() {
        use beamcraft_engine::element::ElementKind;
        use beamcraft_engine::query::snapshot::ViewSnapshot;
        use beamcraft_geom::Translation3;
        let developed = 100.0 + 9.0 * core::f64::consts::FRAC_PI_2;
        let mut authored = plate(rectangle(100.0, developed), 2.0);
        authored.bends = vec![BendRecord {
            operation_id: op(2),
            spec: fold(50.0, 8.0, core::f64::consts::FRAC_PI_2),
        }];
        let body = crate::engine::command::evaluate_plate(&authored).unwrap();
        let element = beamcraft_engine::scene::SceneElement::new(
            authored.id,
            ElementKind::Plate,
            Translation3::new(0.0, 0.0, 0.0).unwrap(),
            body.solid.scene_mesh(),
        )
        .with_orientation([0.0, 0.0, 0.0, 1.0]);
        ViewSnapshot::build(
            beamcraft_engine::query::snapshot::ViewPin::new(
                beamcraft_model::digest::Sha256::digest(b"pin").unwrap(),
                1,
            ),
            vec![element],
            &beamcraft_engine::limits::Limits::default(),
        )
        .unwrap();
    }

    /// A right-angle fold of a 2 mm sheet on r 8 through the middle of a 100 mm wide blank:
    /// the first leg lies in `z = 0` over `y < 50 - 9 pi/4`, the second rises from
    /// `(50 - 9 pi/4 + 9, 9)`.
    fn folded_angle() -> AuthoredPlate {
        let mut authored = plate(
            rectangle(100.0, 100.0 + 9.0 * core::f64::consts::FRAC_PI_2),
            2.0,
        );
        authored.bends = vec![BendRecord {
            operation_id: op(2),
            spec: fold(50.0, 8.0, core::f64::consts::FRAC_PI_2),
        }];
        authored
    }

    /// The area of the regular inscribed polygon of radius `radius`: the closed form of a
    /// round hole's area, independent of the generator that authored the polygon.
    fn ngon_area(polygon: &[[f64; 2]], radius: f64) -> f64 {
        let sides = polygon.len() as f64;
        0.5 * sides * radius * radius * (core::f64::consts::TAU / sides).sin()
    }

    fn pass(point: [f64; 3], direction: [f64; 3], depth: f64, diameter: f64) -> CutByPass {
        CutByPass {
            target_id: id(1),
            operation_id: op(3),
            point_mm: point,
            direction,
            depth_mm: depth,
            diameter_mm: diameter,
        }
    }

    /// A pass normal to the first leg, started on its face, cuts that leg alone: one round
    /// record centred exactly where the axis crosses the mid-surface, authored on the
    /// developed blank, and the replay removes the polygon's prism from the bent body.
    #[test]
    fn a_pass_through_one_leg_cuts_one_hole_of_the_developed_blank() {
        let authored = folded_angle();
        let plain = crate::engine::command::evaluate_plate(&authored).unwrap();
        let command = pass([40.0, 20.0, 1.0], [0.0, 0.0, -1.0], 4.0, 14.0);
        let outcome = cut_by_pass(&command, Some(&authored), &|_| false, 0).unwrap();
        let hole = outcome.holes.first().unwrap();
        assert_eq!(
            (hole.portion, hole.operation_id, hole.centre_mm),
            (0, op(3), [40.0, 20.0])
        );
        let record = outcome.authored.hole_records.first().unwrap();
        assert_eq!(record.ordinal, 0);
        assert_eq!(record.kind, HoleKind::Hole);
        assert_eq!(
            record.polygon_mm,
            HoleSpec::Round {
                centre_mm: [40.0, 20.0],
                diameter_mm: 14.0
            }
            .polygon()
            .unwrap()
        );
        assert_eq!(outcome.fingerprint, command.content_fingerprint().unwrap());
        let holed = crate::engine::command::evaluate_plate(&outcome.authored).unwrap();
        assert_eq!(holed.hole_count, 1);
        assert_eq!(
            plain.algorithm(),
            crate::engine::command::BENT_VOLUME_ALGORITHM
        );
        assert_eq!(
            holed.algorithm(),
            crate::engine::command::BENT_HOLED_VOLUME_ALGORITHM
        );
        // The removed volume is the hole's prism, `area x thickness`, exactly.
        let prism = ngon_area(&record.polygon_mm, 7.0) * 2.0;
        close(
            plain.quantities().volume_mm3 - holed.quantities().volume_mm3,
            prism,
            1e-9,
        );
        assert_eq!(
            holed.quantities().volume_gross_mm3,
            plain.quantities().volume_gross_mm3
        );
        assert_eq!(holed.arc_deviation_mm, plain.arc_deviation_mm);
        // The hole walls carry the through-hole ids beside the loft's own faces, and the two
        // rims lie on the leg's faces.
        let faces = holed.solid.scene_mesh().face_table;
        assert!(faces.iter().any(|face| face == "cut:f.h0.s0"));
        assert!(faces.iter().any(|face| face == "ruled:w20"));
        let rims = holed
            .solid
            .vertices()
            .iter()
            .filter(|v| (v[0] - 40.0).hypot(v[1] - 20.0) <= 7.0 + 1e-9 && v[2].abs() == 1.0)
            .count();
        assert_eq!(rims, 2 * record.polygon_mm.len());
    }

    /// The maintainer's own example on a right-angle fold: a diagonal pass through the first
    /// leg reaches the second leg only when it runs deep enough. A local pass cuts one leg
    /// and a deeper one both, each hole centred where the axis crosses that leg's
    /// mid-surface, at the closed-form positions on the developed blank.
    #[test]
    fn a_deeper_pass_reaches_the_second_leg_and_a_local_one_does_not() {
        let authored = folded_angle();
        let plain = crate::engine::command::evaluate_plate(&authored).unwrap();
        let (mid, half) = (9.0, core::f64::consts::FRAC_1_SQRT_2);
        // The pass starts 6 mm under the first leg and meets its mid-surface 20 mm up the
        // blank; the line is `z = y - 20`.
        let start = [40.0, 14.0, -6.0];
        let direction = [0.0, half, half];
        let local = cut_by_pass(
            &pass(start, direction, 20.0, 10.0),
            Some(&authored),
            &|_| false,
            4,
        )
        .unwrap();
        assert_eq!(local.holes.len(), 1);
        assert_eq!(local.authored.hole_records.first().unwrap().ordinal, 4);
        let deep = cut_by_pass(
            &pass(start, direction, 70.0, 10.0),
            Some(&authored),
            &|_| false,
            0,
        )
        .unwrap();
        let portions: Vec<usize> = deep.holes.iter().map(|hole| hole.portion).collect();
        assert_eq!(portions, [0, 1]);
        assert_eq!(deep.holes.first().unwrap().operation_id, op(3));
        assert_eq!(
            deep.holes.get(1).unwrap().operation_id,
            derived_op_id(op(3), 1).unwrap()
        );
        let ordinals: Vec<usize> = deep
            .authored
            .hole_records
            .iter()
            .map(|record| record.ordinal)
            .collect();
        assert_eq!(ordinals, [0, 1]);
        // Closed forms: the first hole where the line meets `z = 0`; the second where it
        // meets the second leg's mid-plane, `y = tangent + mid radius`, at `z = y - 20`,
        // which is `z - 9` up the leg from the end of the bend region.
        let tangent = 50.0 - mid * core::f64::consts::FRAC_PI_4;
        let leg2 = tangent + mid;
        let centres = [
            [40.0, 20.0],
            [
                40.0,
                50.0 + mid * core::f64::consts::FRAC_PI_4 + (leg2 - 20.0 - mid),
            ],
        ];
        for (hole, centre) in deep.holes.iter().zip(centres) {
            close(hole.centre_mm[0], centre[0], 1e-12);
            close(hole.centre_mm[1], centre[1], 1e-12);
        }
        for (record, hole) in deep.authored.hole_records.iter().zip(&deep.holes) {
            assert_eq!(
                record.polygon_mm,
                HoleSpec::Round {
                    centre_mm: hole.centre_mm,
                    diameter_mm: 10.0
                }
                .polygon()
                .unwrap()
            );
        }
        let holed = crate::engine::command::evaluate_plate(&deep.authored).unwrap();
        assert_eq!(holed.hole_count, 2);
        let prism = ngon_area(&deep.authored.hole_records.first().unwrap().polygon_mm, 5.0) * 2.0;
        close(
            plain.quantities().volume_mm3 - holed.quantities().volume_mm3,
            2.0 * prism,
            1e-9,
        );
        // The second hole goes through the vertical leg: its rims sit on both of its faces,
        // `leg2 ± 1` across, around the point 30 mm up the leg from the bend region's end.
        let z = leg2 - 20.0;
        let rims = holed
            .solid
            .vertices()
            .iter()
            .filter(|v| {
                ((v[1] - (leg2 - 1.0)).abs() <= 1e-9 || (v[1] - (leg2 + 1.0)).abs() <= 1e-9)
                    && ((v[0] - 40.0).hypot(v[2] - z) - 5.0).abs() <= 1e-9
            })
            .count();
        assert_eq!(rims, 48);
    }

    /// Every documented refusal keeps its code, names its field and appends nothing.
    #[test]
    fn a_pass_that_cannot_be_served_refuses_with_typed_errors() {
        let authored = folded_angle();
        let down = [0.0, 0.0, -1.0];
        let refused = |command: &CutByPass, plate: Option<&AuthoredPlate>| {
            cut_by_pass(command, plate, &|_| false, 0).unwrap_err()
        };
        let error = refused(&pass([40.0, 20.0, 50.0], down, 10.0, 10.0), Some(&authored));
        assert_eq!(
            (error.code, error.field, error.message),
            (ErrorCode::InvalidArgument, "point_mm", PASS_MISSES)
        );
        let steep = 75_f64.to_radians();
        for (command, field, message) in [
            // The pass ends inside the first leg, and starts inside it.
            (
                pass([40.0, 20.0, 1.0], down, 1.5, 10.0),
                "depth_mm",
                PASS_BLIND,
            ),
            (
                pass([40.0, 20.0, 0.5], down, 5.0, 10.0),
                "depth_mm",
                PASS_BLIND,
            ),
            // 75 degrees off the first leg's normal.
            (
                pass(
                    [40.0, 30.0, 1.0],
                    [0.0, steep.sin(), -steep.cos()],
                    30.0,
                    10.0,
                ),
                "direction",
                PASS_OFF_NORMAL,
            ),
            // In the mid-surface of the first leg.
            (
                pass([40.0, 10.0, 0.0], [0.0, 1.0, 0.0], 30.0, 10.0),
                "direction",
                PASS_ALONG,
            ),
            // Through the bend region, between the two legs.
            (
                pass([40.0, 46.0, -6.0], [0.0, 0.0, 1.0], 20.0, 10.0),
                "point_mm",
                PASS_BEND,
            ),
        ] {
            let error = refused(&command, Some(&authored));
            assert_eq!(error.code, ErrorCode::UnsupportedGeometry, "{field}");
            assert_eq!((error.field, error.message), (field, message), "{field}");
        }
        // A hole that would break out over the blank's end is the strip cut's own admission:
        // an argument error, as a hole of a flat plate that does not fit.
        let error = refused(&pass([4.0, 20.0, 1.0], down, 4.0, 10.0), Some(&authored));
        assert_eq!(
            (error.code, error.field, error.message),
            (ErrorCode::InvalidArgument, "diameter_mm", HOLE_UNFIT)
        );
        // A pass through the first leg that tilts towards the fold runs on into the bend
        // region once it leaves the leg: refused, though the leg itself would be served.
        let error = refused(
            &pass([40.0, 32.0, -6.0], [0.0, 0.8, 0.6], 40.0, 10.0),
            Some(&authored),
        );
        assert_eq!(
            (error.code, error.message),
            (ErrorCode::UnsupportedGeometry, PASS_BEND)
        );
        // A pass that enters or leaves a portion through an edge of the blank refuses: the
        // chord through the thickness meets material there that no hole removes. The example
        // of the first review of this slice: the second leg is crossed beyond its end, so it
        // is not cut, but the chord still lies partly inside it.
        let error = refused(
            &pass(
                [40.0, 9.8, -6.0],
                [0.0, 0.5, 0.8660254037844386],
                100.0,
                10.0,
            ),
            Some(&authored),
        );
        assert_eq!(
            (error.code, error.message),
            (ErrorCode::UnsupportedGeometry, PASS_EDGE)
        );
        // Through the near edge of the first leg, and through its side along the fold
        // direction: once with the axis crossing the leg outside it, once inside it.
        for command in [
            pass(
                [40.0, 0.5, 1.0],
                [0.0, -0.5773502691896258, -0.816496580927726],
                6.0,
                4.0,
            ),
            pass([0.2, 20.0, 1.0], [-0.28, 0.0, -0.96], 4.0, 10.0),
            pass([0.4, 20.0, 1.0], [-0.28, 0.0, -0.96], 4.0, 10.0),
        ] {
            let error = refused(&command, Some(&authored));
            assert_eq!(
                (error.code, error.field, error.message),
                (ErrorCode::UnsupportedGeometry, "point_mm", PASS_EDGE),
                "{command:?}"
            );
        }
        // Nearly parallel to the first leg, inside its thickness band just beyond its free
        // edge, and stopped short of it: the chord beyond the end of the pass meets nothing.
        let error = refused(
            &pass([40.0, -5.0, 0.5], [0.0, 0.96, -0.28], 3.0, 4.0),
            Some(&authored),
        );
        assert_eq!(
            (error.code, error.field, error.message),
            (ErrorCode::InvalidArgument, "point_mm", PASS_MISSES)
        );
        // The targets: a flat plate, a roll, another element and a missing plate.
        let command = pass([40.0, 20.0, 1.0], down, 4.0, 10.0);
        let mut flat = folded_angle();
        flat.bends = Vec::new();
        assert_eq!(refused(&command, Some(&flat)).field, "target_id");
        let mut rolled = plate(rectangle(100.0, 20.0), 2.0);
        rolled.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Roll {
                a_mm: [0.0, 0.0, 0.0],
                b_mm: [100.0, 0.0, 0.0],
                radius_mm: 8.0,
                radius_b_mm: None,
            },
        }];
        assert_eq!(refused(&command, Some(&rolled)).field, "target_id");
        assert_eq!(
            refused(&command, Some(&rolled)).code,
            ErrorCode::UnsupportedGeometry
        );
        let mut other = folded_angle();
        other.id = id(9);
        assert_eq!(refused(&command, Some(&other)).code, ErrorCode::NotFound);
        assert_eq!(refused(&command, None).code, ErrorCode::UnsupportedGeometry);
        // A used identity, the record cap and the ordinal cap.
        let used = cut_by_pass(&command, Some(&authored), &|id| *id == op(3), 0).unwrap_err();
        assert_eq!(used.code, ErrorCode::DuplicateId);
        let mut full = authored.clone();
        for index in 0..MAX_HOLES {
            full.hole_records.push(HoleRecord {
                operation_id: op(4),
                ordinal: index,
                polygon_mm: HoleSpec::Round {
                    centre_mm: [40.0, 20.0],
                    diameter_mm: 10.0,
                }
                .polygon()
                .unwrap(),
                kind: HoleKind::Hole,
                axis_direction_mm: [0.0, 0.0, 1.0],
                owner: None,
            });
        }
        let cap = cut_by_pass(&command, Some(&full), &|_| false, MAX_HOLES).unwrap_err();
        assert_eq!(cap.code, ErrorCode::LimitExceeded);
        let last = cut_by_pass(&command, Some(&authored), &|_| false, 999).unwrap();
        assert_eq!(last.authored.hole_records.first().unwrap().ordinal, 999);
        let deep = pass(
            [40.0, 14.0, -6.0],
            [
                0.0,
                core::f64::consts::FRAC_1_SQRT_2,
                core::f64::consts::FRAC_1_SQRT_2,
            ],
            70.0,
            10.0,
        );
        assert_eq!(
            cut_by_pass(&deep, Some(&authored), &|_| false, 999)
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
        // An argument error comes before any geometry: a non-unit direction on a missing plate.
        let bad = CutByPass {
            direction: [0.0, 0.0, 2.0],
            ..command
        };
        let error = cut_by_pass(&bad, None, &|_| false, 0).unwrap_err();
        assert_eq!(
            (error.code, error.field),
            (ErrorCode::InvalidArgument, "direction")
        );
    }

    /// A hole record of a bent plate is a hole of the developed blank: one inside a flat run
    /// is cut normal to that run, whichever run it is, and two records of one run are cut
    /// together; one in a bend region, over a blank edge or on a roll refuses.
    #[test]
    fn a_hole_record_is_cut_through_the_flat_run_it_lies_in() {
        let authored = folded_angle();
        let plain = crate::engine::command::evaluate_plate(&authored).unwrap();
        let round = |operation: OpId, ordinal: usize, centre: [f64; 2]| {
            record(operation, ordinal, centre, 12.0)
        };
        let leg2 = 50.0 + 9.0 * core::f64::consts::FRAC_PI_4 + 30.0;
        let mut holed = authored.clone();
        // Two records in the first run and one in the second.
        holed.hole_records = vec![
            round(op(4), 0, [40.0, 20.0]),
            round(op(5), 1, [60.0, leg2]),
            round(op(6), 2, [20.0, 20.0]),
        ];
        let body = crate::engine::command::evaluate_plate(&holed).unwrap();
        assert_eq!(body.hole_count, 3);
        let prism = ngon_area(&holed.hole_records.first().unwrap().polygon_mm, 6.0) * 2.0;
        close(
            plain.quantities().volume_mm3 - body.quantities().volume_mm3,
            3.0 * prism,
            1e-9,
        );
        // Each record of the first run keeps its own wall set, and both rings lie on both
        // faces of the run.
        let faces = &body.solid.scene_mesh().face_table;
        assert!(faces.iter().any(|face| face == "cut:f.h0.s0"));
        assert!(faces.iter().any(|face| face == "cut:f.h2.s0"));
        let on_face = |centre: [f64; 2]| {
            body.solid
                .vertices()
                .iter()
                .filter(|v| {
                    v[2].abs() == 1.0
                        && ((v[0] - centre[0]).hypot(v[1] - centre[1]) - 6.0).abs() <= 1e-9
                })
                .count()
        };
        assert_eq!(on_face([40.0, 20.0]), 56);
        assert_eq!(on_face([20.0, 20.0]), 56);
        let face = 50.0 - 9.0 * core::f64::consts::FRAC_PI_4 + 9.0;
        let rims = body
            .solid
            .vertices()
            .iter()
            .filter(|v| {
                ((v[1] - (face - 1.0)).abs() <= 1e-9 || (v[1] - (face + 1.0)).abs() <= 1e-9)
                    && ((v[0] - 60.0).hypot(v[2] - 39.0) - 6.0).abs() <= 1e-9
            })
            .count();
        assert_eq!(rims, 56);
        // Two records that meet refuse the run together, as two holes of one plate do.
        let mut touching = authored.clone();
        touching.hole_records = vec![round(op(4), 0, [40.0, 20.0]), round(op(6), 1, [51.0, 20.0])];
        assert_eq!(
            crate::engine::command::evaluate_plate(&touching)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        for centre in [[40.0, 46.0], [40.0, 3.0]] {
            let mut unfit = authored.clone();
            unfit.hole_records = vec![round(op(4), 0, centre)];
            let error = crate::engine::command::evaluate_plate(&unfit).unwrap_err();
            assert_eq!(
                (error.code, error.field, error.message),
                (ErrorCode::UnsupportedGeometry, "hole", HOLE_OFF_RUN),
                "{centre:?}"
            );
        }
        // Inside its run's cross range but over the blank's end: the strip cut refuses.
        let mut unfit = authored.clone();
        unfit.hole_records = vec![round(op(4), 0, [2.0, 20.0])];
        assert_eq!(
            crate::engine::command::evaluate_plate(&unfit)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // A roll has no flat run.
        let mut rolled = plate(rectangle(100.0, 20.0), 2.0);
        rolled.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Roll {
                a_mm: [0.0, 0.0, 0.0],
                b_mm: [100.0, 0.0, 0.0],
                radius_mm: 8.0,
                radius_b_mm: None,
            },
        }];
        rolled.hole_records = vec![round(op(4), 0, [50.0, 10.0])];
        assert_eq!(
            crate::engine::command::evaluate_plate(&rolled)
                .unwrap_err()
                .field,
            "hole"
        );
        // A polygon cut is not a hole of the developed blank: no general cut is admitted.
        let mut cut = authored.clone();
        cut.hole_records = vec![HoleRecord {
            kind: HoleKind::PolygonCut,
            ..round(op(4), 0, [40.0, 20.0])
        }];
        assert_eq!(
            crate::engine::command::evaluate_plate(&cut)
                .unwrap_err()
                .field,
            "bend"
        );
    }

    /// The holed bent body reaches the viewport: its face table passes the scene face rules.
    #[test]
    fn a_holed_bent_plate_builds_a_view_snapshot() {
        use beamcraft_engine::element::ElementKind;
        use beamcraft_engine::query::snapshot::ViewSnapshot;
        use beamcraft_geom::Translation3;
        let mut authored = folded_angle();
        authored.hole_records = vec![HoleRecord {
            operation_id: op(3),
            ordinal: 0,
            polygon_mm: HoleSpec::Round {
                centre_mm: [40.0, 20.0],
                diameter_mm: 14.0,
            }
            .polygon()
            .unwrap(),
            kind: HoleKind::Hole,
            axis_direction_mm: [0.0, 0.0, 1.0],
            owner: None,
        }];
        let body = crate::engine::command::evaluate_plate(&authored).unwrap();
        let element = beamcraft_engine::scene::SceneElement::new(
            authored.id,
            ElementKind::Plate,
            Translation3::new(0.0, 0.0, 0.0).unwrap(),
            body.solid.scene_mesh(),
        )
        .with_orientation([0.0, 0.0, 0.0, 1.0]);
        ViewSnapshot::build(
            beamcraft_engine::query::snapshot::ViewPin::new(
                beamcraft_model::digest::Sha256::digest(b"pin").unwrap(),
                1,
            ),
            vec![element],
            &beamcraft_engine::limits::Limits::default(),
        )
        .unwrap();
    }

    /// A round hole record of the given centre on the developed blank.
    fn record(operation: OpId, ordinal: usize, centre: [f64; 2], diameter: f64) -> HoleRecord {
        HoleRecord {
            operation_id: operation,
            ordinal,
            polygon_mm: HoleSpec::Round {
                centre_mm: centre,
                diameter_mm: diameter,
            }
            .polygon()
            .unwrap(),
            kind: HoleKind::Hole,
            axis_direction_mm: [0.0, 0.0, 1.0],
            owner: None,
        }
    }

    /// A blank whose fold line is not axis-aligned (the example of the first review of this
    /// slice): the two corners of a broad face on one side of the strip share their `u` only
    /// in exact arithmetic, so a corner chosen by the raw projection can be the wrong one and
    /// every ring of the run lands mirrored across the run's mid-line while the body stays
    /// certifiable. Both holes are cut where they are authored on the developed blank: one in
    /// the first run, off its mid-line, where a mirror would move it; one in the last run,
    /// which the 2 rad fold tilted out of the blank's plane.
    #[test]
    fn a_hole_of_a_rotated_blank_is_cut_at_its_authored_developed_position() {
        let (axis, cross) = ([0.8, 0.6], [-0.6, 0.8]);
        let corner = |s: f64, m: f64| [axis[0] * s + cross[0] * m, axis[1] * s + cross[1] * m, 0.0];
        let mut authored = plate(
            vec![
                corner(0.0, 0.0),
                corner(100.0, 0.0),
                corner(100.0, 40.0),
                corner(0.0, 40.0),
            ],
            2.0,
        );
        // The fold line runs 7.5 mm up the blank; the bend consumes 5 mm of the developed
        // length (mid radius 2.5 over 2 rad), so the flat runs are 0 to 5 and 10 to 40.
        authored.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Fold {
                a_mm: [-4.5, 6.0, 0.0],
                b_mm: [75.5, 66.0, 0.0],
                radius_mm: 1.5,
                angle_rad: 2.0,
            },
        }];
        let spec = authored.bends.first().map(|record| record.spec).unwrap();
        let folded = super::fold(&authored, &[&spec]).unwrap();
        let frame = folded.frame;
        // The blank's corner is the origin of its own frame and its length runs 100 mm.
        assert!(frame.s_min.abs() <= 1e-12 && frame.m_min.abs() <= 1e-12);
        close(frame.along, 100.0, 1e-12);
        // The hole centres on the developed blank, back in element coordinates.
        let on_blank = |u: f64, v: f64| {
            [
                axis[0] * u
                    + cross[0] * v
                    + frame.axis[0] * frame.s_min
                    + frame.cross[0] * frame.m_min,
                axis[1] * u
                    + cross[1] * v
                    + frame.axis[1] * frame.s_min
                    + frame.cross[1] * frame.m_min,
            ]
        };
        let mut holed = authored.clone();
        holed.hole_records = vec![
            record(op(3), 0, on_blank(25.0, 1.25), 2.0),
            record(op(4), 1, on_blank(60.0, 20.0), 2.0),
        ];
        let plain = crate::engine::command::evaluate_plate(&authored).unwrap();
        let body = crate::engine::command::evaluate_plate(&holed).unwrap();
        assert_eq!(body.hole_count, 2);
        let prism = ngon_area(&holed.hole_records.first().unwrap().polygon_mm, 1.0) * 2.0;
        close(
            plain.quantities().volume_mm3 - body.quantities().volume_mm3,
            2.0 * prism,
            1e-9,
        );
        // Every vertex of each authored ring lies on both faces of its run, at its `u` along
        // the fold line and its distance up the run.
        let axis3 = [frame.axis[0], frame.axis[1], 0.0];
        let cross3 = [frame.cross[0], frame.cross[1], 0.0];
        let origin = [
            frame.axis[0] * frame.s_min + frame.cross[0] * frame.m_min,
            frame.axis[1] * frame.s_min + frame.cross[1] * frame.m_min,
            0.0,
        ];
        let vertices: Vec<[f64; 3]> = body.solid.vertices().to_vec();
        for hole in &holed.hole_records {
            for point in &hole.polygon_mm {
                let u = point[0] * frame.axis[0] + point[1] * frame.axis[1] - frame.s_min;
                let v = point[0] * frame.cross[0] + point[1] * frame.cross[1] - frame.m_min;
                let run = folded
                    .walk
                    .runs
                    .iter()
                    .find(|run| run.developed[0] <= v && v <= run.developed[1])
                    .unwrap();
                let up = v - run.developed[0];
                let across = run.p0[0] + run.heading[0] * up;
                let mid = [
                    origin[0] + u * axis3[0] + across * cross3[0],
                    origin[1] + u * axis3[1] + across * cross3[1],
                    run.p0[1] + run.heading[1] * up,
                ];
                let normal3 = [
                    -run.heading[1] * cross3[0],
                    -run.heading[1] * cross3[1],
                    run.heading[0],
                ];
                for side in [1.0, -1.0] {
                    let rim = [
                        mid[0] + side * normal3[0],
                        mid[1] + side * normal3[1],
                        mid[2] + side * normal3[2],
                    ];
                    let nearest = vertices
                        .iter()
                        .map(|v| {
                            (v[0] - rim[0]).powi(2)
                                + (v[1] - rim[1]).powi(2)
                                + (v[2] - rim[2]).powi(2)
                        })
                        .fold(f64::INFINITY, f64::min)
                        .sqrt();
                    assert!(
                        nearest <= 1e-9,
                        "no rim vertex at {rim:?} for the authored point {point:?}: nearest {nearest}"
                    );
                }
            }
        }
    }

    /// The pass decides in the frame of the fold, whatever the fold's direction: on the rotated
    /// blank of the first review a pass square to the first run lands its hole exactly where
    /// the axis crosses the blank.
    #[test]
    fn a_pass_over_a_rotated_blank_lands_its_hole_where_the_axis_crosses() {
        let (axis, cross) = ([0.8, 0.6], [-0.6, 0.8]);
        let corner = |s: f64, m: f64| [axis[0] * s + cross[0] * m, axis[1] * s + cross[1] * m, 0.0];
        let mut authored = plate(
            vec![
                corner(0.0, 0.0),
                corner(100.0, 0.0),
                corner(100.0, 40.0),
                corner(0.0, 40.0),
            ],
            2.0,
        );
        authored.bends = vec![BendRecord {
            operation_id: op(2),
            spec: BendSpec::Fold {
                a_mm: [-4.5, 6.0, 0.0],
                b_mm: [75.5, 66.0, 0.0],
                radius_mm: 1.5,
                angle_rad: 2.0,
            },
        }];
        // 25 mm along and 1.25 mm up the blank: inside the first run, off its mid-line.
        let centre = [
            axis[0] * 25.0 + cross[0] * 1.25,
            axis[1] * 25.0 + cross[1] * 1.25,
        ];
        let command = CutByPass {
            target_id: id(1),
            operation_id: op(3),
            point_mm: [centre[0], centre[1], 1.0],
            direction: [0.0, 0.0, -1.0],
            depth_mm: 4.0,
            diameter_mm: 2.0,
        };
        let plain = crate::engine::command::evaluate_plate(&authored).unwrap();
        let outcome = cut_by_pass(&command, Some(&authored), &|_| false, 0).unwrap();
        let hole = outcome.holes.first().unwrap();
        assert_eq!((outcome.holes.len(), hole.portion), (1, 0));
        close(hole.centre_mm[0], centre[0], 1e-12);
        close(hole.centre_mm[1], centre[1], 1e-12);
        let body = crate::engine::command::evaluate_plate(&outcome.authored).unwrap();
        let ring = &outcome.authored.hole_records.first().unwrap().polygon_mm;
        close(
            plain.quantities().volume_mm3 - body.quantities().volume_mm3,
            ngon_area(ring, 1.0) * 2.0,
            1e-9,
        );
    }

    /// A fold the other way: its bend region lies on the other side of the blank's plane, so
    /// the wedge of the bend test swaps. A pass through that bend region refuses there too,
    /// and the diagonal through both legs cuts both at the developed places of the upward
    /// fold.
    #[test]
    fn a_pass_over_a_fold_the_other_way_cuts_both_legs_and_refuses_its_bend() {
        let mut authored = folded_angle();
        let down = [
            0.0,
            core::f64::consts::FRAC_1_SQRT_2,
            -core::f64::consts::FRAC_1_SQRT_2,
        ];
        if let Some(record) = authored.bends.first_mut() {
            record.spec = fold(50.0, 8.0, -core::f64::consts::FRAC_PI_2);
        }
        let error = cut_by_pass(
            &pass([40.0, 46.0, 6.0], [0.0, 0.0, -1.0], 20.0, 10.0),
            Some(&authored),
            &|_| false,
            0,
        )
        .unwrap_err();
        assert_eq!(
            (error.code, error.message),
            (ErrorCode::UnsupportedGeometry, PASS_BEND)
        );
        let plain = crate::engine::command::evaluate_plate(&authored).unwrap();
        let outcome = cut_by_pass(
            &pass([40.0, 14.0, 6.0], down, 70.0, 10.0),
            Some(&authored),
            &|_| false,
            0,
        )
        .unwrap();
        let portions: Vec<usize> = outcome.holes.iter().map(|hole| hole.portion).collect();
        assert_eq!(portions, [0, 1]);
        let (mid, quarter) = (9.0, core::f64::consts::FRAC_PI_4);
        let leg = 50.0 - mid * quarter + mid;
        let centres = [
            [40.0, 20.0],
            [40.0, 50.0 + mid * quarter + (leg - 20.0 - mid)],
        ];
        for (hole, centre) in outcome.holes.iter().zip(centres) {
            close(hole.centre_mm[0], centre[0], 1e-12);
            close(hole.centre_mm[1], centre[1], 1e-12);
        }
        let body = crate::engine::command::evaluate_plate(&outcome.authored).unwrap();
        let prism = ngon_area(
            &outcome.authored.hole_records.first().unwrap().polygon_mm,
            5.0,
        ) * 2.0;
        close(
            plain.quantities().volume_mm3 - body.quantities().volume_mm3,
            2.0 * prism,
            1e-9,
        );
    }

    /// A pass with a component along the fold direction: its hole sits where the axis crosses
    /// the leg, drifted along the fold, and the bend test reads where the pass is along the
    /// fold direction. In the section plane the pass runs into the bend region, but started
    /// near the blank's end and drifting along the fold it has left the blank first.
    #[test]
    fn a_pass_along_the_fold_direction_is_placed_and_tested_over_the_blank() {
        let authored = folded_angle();
        let outcome = cut_by_pass(
            &pass([40.0, 20.0, 1.0], [0.28, 0.0, -0.96], 4.0, 10.0),
            Some(&authored),
            &|_| false,
            0,
        )
        .unwrap();
        let hole = outcome.holes.first().unwrap();
        assert_eq!((outcome.holes.len(), hole.portion), (1, 0));
        close(hole.centre_mm[0], 40.0 + 0.28 / 0.96, 1e-12);
        close(hole.centre_mm[1], 20.0, 1e-12);
        let refused = |point: [f64; 3], direction: [f64; 3]| {
            cut_by_pass(
                &pass(point, direction, 60.0, 10.0),
                Some(&authored),
                &|_| false,
                0,
            )
            .unwrap_err()
        };
        let error = refused([40.0, 30.0, 5.0], [0.0, 1.0, 0.0]);
        assert_eq!(
            (error.code, error.message),
            (ErrorCode::UnsupportedGeometry, PASS_BEND)
        );
        let error = refused([99.0, 30.0, 5.0], [0.9, 0.435889894354067, 0.0]);
        assert_eq!(
            (error.code, error.field, error.message),
            (ErrorCode::InvalidArgument, "point_mm", PASS_MISSES)
        );
        // Exactly along the fold direction the pass stays on one line of the section: from
        // inside the hollow of the bend it meets nothing, on the mid radius it meets the bend.
        let error = refused([40.0, 47.174, 4.7574], [1.0, 0.0, 0.0]);
        assert_eq!(
            (error.code, error.message),
            (ErrorCode::InvalidArgument, PASS_MISSES)
        );
        assert_eq!(
            refused([40.0, 49.2954, 2.636], [1.0, 0.0, 0.0]).message,
            PASS_BEND
        );
    }
}
