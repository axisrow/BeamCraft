// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Cuts along one edge of a part (A13): chamfers, and the grooves welds need.
//!
//! The record keeps the new surface only. On replay it is closed on the outside of the body, a
//! hair off both faces, and swept along the edge; the prism is then subtracted in convex pieces.
//! So the cutter never lies in a face of the part, and a rounding in the last digits of an edge
//! leaves no sliver.

use crate::engine::command::AuthoredPlate;
use crate::engine::cut::{CutByPlaneOutcome, CutTarget, admit_record, pin_next_ordinal};
use crate::engine::member::AuthoredMember;
use crate::kernel::convex_cut::{PrismFrame, subtract_pieces};
use crate::model::command::{CutRecord, KeepSide};
use crate::model::command::{WeldGroove, WeldRun, WeldSpec};
use crate::model::edge_cut::{ChamferEdge, EdgeCut, EdgeEnd, EdgeShape};
use beamcraft_engine::footprint::Footprint;
use beamcraft_engine::solid::SolidMesh;
use beamcraft_kernel::contact::contains;
use beamcraft_kernel::edge::{OuterEdge, outer_edge};
use beamcraft_kernel::ops::{Body, CapFamily, CutPlane, OpCode, OpFailure, OpResult};
use beamcraft_kernel::topology::Limits;
use beamcraft_kernel::trimesh::TriMesh;
use beamcraft_model::command::{CommandError, Placement};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};

use super::bolt::{to_local_point, to_local_vector};
use super::weld_groove::surfaces;
use super::weld_joint::{PartBody, along, dot, sub, tangent};

type Vector = [f64; 3];

/// How far the cutter stands off the faces, in millimetres.
const CLEAR_MM: f64 = 0.1;
/// How far past a free end a full cut runs, in millimetres.
const PAST_END_MM: f64 = 1.0;
/// The sine of a turn below which a profile runs straight on.
const STRAIGHT: f64 = 1e-6;
/// How far a picked point may lie from the edge, in millimetres.
const PICK_MM: f64 = 0.5;

fn refused(message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::UnsupportedGeometry, "edge", message)
}

fn cross([ax, ay, az]: Vector, [bx, by, bz]: Vector) -> Vector {
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

/// The profile as convex cutters that may overlap, each closed outside both faces.
///
/// The profile is split where the part keeps a corner. Each run between two splits goes on along
/// its own first and last piece until it leaves the part, so no two cutters share a side.
fn cutters(profile: &[[f64; 2]]) -> Option<Vec<Vec<[f64; 2]>>> {
    let turn = |[ax, ay]: [f64; 2], [bx, by]: [f64; 2], [cx, cy]: [f64; 2]| {
        let ([ux, uy], [vx, vy]) = ([bx - ax, by - ay], [cx - bx, cy - by]);
        (ux * vy - uy * vx) / (ux.hypot(uy) * vx.hypot(vy))
    };
    // Points in the middle of a straight piece say nothing.
    let mut points: Vec<[f64; 2]> = Vec::with_capacity(profile.len());
    for (at, point) in profile.iter().enumerate() {
        let straight = match (points.last(), profile.get(at + 1)) {
            (Some(before), Some(after)) => turn(*before, *point, *after).abs() < STRAIGHT,
            _ => false,
        };
        if !straight {
            points.push(*point);
        }
    }
    let mut runs: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut run: Vec<[f64; 2]> = Vec::new();
    for (at, point) in points.iter().enumerate() {
        run.push(*point);
        if let (Some(before), Some(after)) = (
            at.checked_sub(1).and_then(|i| points.get(i)),
            points.get(at + 1),
        ) && turn(*before, *point, *after) < 0.0
        {
            runs.push(std::mem::replace(&mut run, vec![*point]));
        }
    }
    runs.push(run);
    // A profile that ends away from the second face ends at the far side of the part.
    let [last_reach, bottom] = *points.last()?;
    let floor = (last_reach > CLEAR_MM).then_some(bottom + CLEAR_MM);
    runs.into_iter().map(|run| close(run, floor)).collect()
}

/// One convex run of a profile closed on the outside.
fn close(mut run: Vec<[f64; 2]>, floor: Option<f64>) -> Option<Vec<[f64; 2]>> {
    let ([first, second, ..], [.., before, last]) = (run.as_slice(), run.as_slice()) else {
        return None;
    };
    let [dx, dy] = [second[0] - first[0], second[1] - first[1]];
    if dy <= 0.0 {
        return None;
    }
    let start = [first[0] - dx * (first[1] + CLEAR_MM) / dy, -CLEAR_MM];
    let [dx, dy] = [last[0] - before[0], last[1] - before[1]];
    let end = if dx < 0.0 {
        [-CLEAR_MM, last[1] + dy * (last[0] + CLEAR_MM) / -dx]
    } else if dy > 0.0 {
        [last[0], last[1] + CLEAR_MM]
    } else {
        return None;
    };
    *run.first_mut()? = start;
    *run.last_mut()? = end;
    if let Some(floor) = floor
        && end[1] > floor
        && let [.., before, last] = run.as_mut_slice()
    {
        // Down to the far side only.
        let t = (floor - before[1]) / (last[1] - before[1]);
        *last = [before[0] + (last[0] - before[0]) * t, floor];
    }
    let end = *run.last()?;
    if end[0] > -CLEAR_MM {
        run.push([-CLEAR_MM, end[1]]);
    }
    run.push([-CLEAR_MM, -CLEAR_MM]);
    Some(run)
}

/// The result of one edge cut over `body`.
pub(crate) fn apply(
    body: &Body,
    record: &CutRecord,
    edge: &EdgeCut,
) -> Result<OpResult, CommandError> {
    let unusable = || refused("the profile of the edge cut cannot be swept");
    edge.validate(record.point_mm, record.normal)?;
    let (start, end) = (record.point_mm, edge.end_mm);
    let axis = tangent(start, end).ok_or_else(unusable)?;
    let (first, second) = (record.normal, edge.across);
    let pieces = cutters(&edge.profile_mm).ok_or_else(unusable)?;
    let [reach, depth] = edge.distances_mm();
    // An end is a plane through its point; a bevelled one leans in so far that the profile is
    // full only after the run-out.
    let plane = |at: Vector, into: Vector, end: EdgeEnd| {
        let run_out = end.run_out_mm();
        let normal = if run_out > 0.0 {
            let on_first = sub(along(along(at, into, run_out), first, reach), at);
            let on_second = sub(along(along(at, into, run_out), second, depth), at);
            let normal = cross(on_first, on_second);
            if dot(normal, into) > 0.0 {
                normal.map(|v| -v)
            } else {
                normal
            }
        } else {
            into.map(|v| -v)
        };
        CutPlane::new(at, normal)
    };
    let [at_start, at_end] = edge.ends;
    let caps = [
        plane(start, axis, at_start),
        plane(end, axis.map(|v| -v), at_end),
    ];
    let frame = PrismFrame {
        origin: start,
        u: first,
        v: second,
        axis,
        range: None,
    };
    subtract_pieces(
        body,
        &pieces,
        &frame,
        &caps,
        CapFamily::Edge,
        record.ordinal,
    )
    .ok_or_else(unusable)?
    .map_err(|failure| map(&failure))
}

fn map(failure: &OpFailure) -> CommandError {
    let message = match failure.code {
        OpCode::OpNoEffect => "the chamfer removes nothing or the whole part",
        _ => "the edge of the part cannot be cut this way; change the distances or the ends",
    };
    CommandError::new(failure.code.f04_code(), "edge", message)
}

/// Whether the body has material at a point.
fn solid_at(mesh: &TriMesh, point: Vector) -> bool {
    contains(mesh, point, Limits::DEFAULT).ok().flatten() == Some(true)
}

/// A point on an edge, moved past the end of the body where nothing is in the way. `out` looks
/// along the edge away from the cut.
pub(super) fn past_end(
    mesh: &TriMesh,
    end: Vector,
    out: Vector,
    legs: [Vector; 2],
    [reach, depth]: [f64; 2],
) -> Vector {
    let [first, second] = legs;
    let hair = CLEAR_MM / 4.0;
    let inside = |along_first: f64, along_second: f64, t: f64| {
        let p = along(along(end, first, along_first), second, along_second);
        solid_at(mesh, along(p, out, t))
    };
    if inside(hair, hair, 3.0 * CLEAR_MM) {
        return end;
    }
    // The end of the part leans out over the cut: go on past the point where it has left it.
    let leans = inside(reach, hair, PAST_END_MM) || inside(hair, depth, PAST_END_MM);
    let past = if leans {
        2.0 * reach.max(depth) + PAST_END_MM
    } else {
        PAST_END_MM
    };
    along(end, out, past)
}

/// Rounds off the noise a stored mesh or a turned placement leaves in a point of the part.
fn tidy(point: Vector) -> Vector {
    point.map(|v| (v * 1e5).round() / 1e5)
}

/// The body as the kernel looks at it.
fn mesh_of(body: &SolidMesh) -> Result<TriMesh, CommandError> {
    TriMesh::from_buffers(body.vertices(), body.triangles())
        .map_err(|_| refused("the body of the part is not closed"))
}

/// The chamfer `command` puts on the edge of `mesh`, the body of the part without it.
fn chamfer(
    command: &ChamferEdge,
    mesh: &TriMesh,
) -> Result<(Vector, Vector, EdgeCut), CommandError> {
    let missing = || refused("the two points must lie on one straight outer edge of the part");
    let [from, to] = command.points_mm;
    let find = |points| {
        outer_edge(mesh, points, PICK_MM, Limits::DEFAULT)
            .map_err(|_| refused("the edges of the part could not be decided"))
    };
    let found = match find([from, to])? {
        Some(found) => found,
        None => {
            // The stored point of a full end lies past the edge: the rest of the chamfer finds it.
            let inner = match command.ends {
                [EdgeEnd::Full, EdgeEnd::Full] => along(from, sub(to, from), 0.5),
                [EdgeEnd::Full, _] => to,
                [_, EdgeEnd::Full] => from,
                _ => return Err(missing()),
            };
            let found = find([inner; 2])?.ok_or_else(missing)?;
            let [low, high] = found.points;
            let axis = tangent(low, high).ok_or_else(missing)?;
            let off = |p: Vector| {
                let off = cross(sub(p, low), axis);
                dot(off, off).sqrt()
            };
            if off(from) > PICK_MM || off(to) > PICK_MM {
                return Err(missing());
            }
            found
        }
    };
    let OuterEdge {
        points: [low, high],
        normals: [one, two],
        mut legs,
        ..
    } = found;
    if command
        .first_face
        .is_some_and(|face| dot(two, face) > dot(one, face))
    {
        legs.reverse();
    }
    let axis = tangent(low, high).ok_or_else(missing)?;
    let length = dot(sub(high, low), axis);
    let on_edge = |p: Vector| dot(sub(p, low), axis).clamp(0.0, length);
    let [a, b] = [on_edge(from), on_edge(to)];
    let forward = a <= b;
    let [first, second] = legs;
    let place = |t: f64, end: EdgeEnd, up: bool| {
        if end != EdgeEnd::Full {
            return along(low, axis, t);
        }
        let (at, out) = if up {
            (high, axis)
        } else {
            (low, axis.map(|v| -v))
        };
        past_end(mesh, at, out, legs, command.distances_mm)
    };
    let [at_start, at_end] = command.ends;
    let start = place(a, at_start, !forward);
    let end = place(b, at_end, forward);
    Ok((
        tidy(start),
        first,
        EdgeCut {
            shape: command.shape,
            end_mm: tidy(end),
            across: second,
            profile_mm: command.profile(),
            ends: command.ends,
            owner: None,
        },
    ))
}

/// Adds a chamfer to a part. `body` is the part's body as it is.
pub fn chamfer_edge(
    command: &ChamferEdge,
    body: &SolidMesh,
    plate: Option<&AuthoredPlate>,
    member: Option<&AuthoredMember>,
    operation_used: &dyn Fn(&OpId) -> bool,
    next_ordinal: u16,
) -> Result<CutByPlaneOutcome, CommandError> {
    command.validate_arguments()?;
    let (found, ordinal) = admit_record(
        command.target_id,
        command.operation_id,
        plate,
        member,
        operation_used,
    )?;
    let (point_mm, normal, edge) = chamfer(command, &mesh_of(body)?)?;
    let record = CutRecord {
        operation_id: command.operation_id,
        ordinal,
        point_mm,
        normal,
        keep: KeepSide::Negative,
        edge: Some(edge),
    };
    record.validate()?;
    pin_next_ordinal(
        CutByPlaneOutcome {
            target: found.appended(record),
            ordinal,
            footprint: Footprint::for_update(command.target_id, false, false, true, false, None)?,
            fingerprint: command.content_fingerprint(false)?,
        },
        next_ordinal,
    )
}

/// Gives an existing chamfer other points, distances or ends. `body` is the part's body without
/// that chamfer.
pub fn update_chamfer(
    command: &ChamferEdge,
    body: &SolidMesh,
    mut target: CutTarget,
) -> Result<CutByPlaneOutcome, CommandError> {
    command.validate_arguments()?;
    let (point_mm, normal, edge) = chamfer(command, &mesh_of(body)?)?;
    let record = target
        .cuts_mut()
        .iter_mut()
        .find(|r| r.operation_id == command.operation_id)
        .ok_or_else(|| {
            CommandError::new(
                ErrorCode::NotFound,
                "operation_id",
                "cut record not found on target",
            )
        })?;
    match &record.edge {
        Some(edge) if edge.owner.is_none() => {}
        Some(_) => return Err(owned()),
        None => {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "operation_id",
                "the record is a plane cut, not a chamfer",
            ));
        }
    }
    record.point_mm = point_mm;
    record.normal = normal;
    record.edge = Some(edge);
    record.validate()?;
    let ordinal = record.ordinal;
    Ok(CutByPlaneOutcome {
        target,
        ordinal,
        footprint: Footprint::for_update(command.target_id, false, false, true, false, None)?,
        fingerprint: command.content_fingerprint(true)?,
    })
}

/// Most segments of one weld that cut a part: a longer line follows a curve, and cutting every
/// chord of it apart would only wear the part out.
const MAX_GROOVE_SEGMENTS: usize = 40;

/// Half of the widest fit-up gap the parts of a weld may be modelled with, in millimetres.
const HALF_GAP_MM: f64 = 1.5;

/// What a groove weld cuts out of one part: the point, the first direction and the rest of each
/// record, in the frame of the part.
pub type GrooveCuts = Vec<(Vector, Vector, EdgeCut)>;

/// The cuts a groove weld needs in its main and its secondary part, one for each segment of its
/// line and each prepared edge. `None` when the line has too many segments to cut.
///
/// The parts are given without the grooves of any weld. `land_mm` keeps the groove that much
/// shallower, for a part where two grooves would otherwise meet in one line.
pub fn groove_cuts(
    weld: ElementId,
    spec: &WeldSpec,
    runs: &[WeldRun],
    parts: [(Option<&PartBody>, &Placement); 2],
    land_mm: f64,
) -> Option<[GrooveCuts; 2]> {
    let mut cuts: [GrooveCuts; 2] = [Vec::new(), Vec::new()];
    let Some(groove) = spec.groove.filter(|groove| groove.prepare) else {
        return Some(cuts);
    };
    if runs.iter().map(|run| run.legs.len()).sum::<usize>() > MAX_GROOVE_SEGMENTS {
        return None;
    }
    let segments = runs
        .iter()
        .flat_map(|run| run.points_mm.windows(2).zip(&run.legs).zip(&run.grooves));
    for ((pair, [opening, depth]), placed) in segments {
        let &[from, to] = pair else { continue };
        let middle = along(from, sub(to, from), 0.5);
        let placed = WeldGroove {
            depth_mm: to_step(placed.depth_mm - land_mm),
            ..*placed
        };
        for (at, away) in [*opening, opening.map(|v| -v)].into_iter().enumerate() {
            let offset = if at == 0 {
                placed.root_start_mm + groove.gap_mm
            } else {
                -placed.root_start_mm
            };
            // The part whose metal the groove would fill, and how far from the line its edge
            // stands: the line runs in the middle of the gap when the parts are modelled apart.
            let near = (placed.depth_mm / 4.0).min(0.2);
            let point = |aside: f64, deep: f64| along(along(middle, away, aside), *depth, deep);
            let within = |body: Option<&PartBody>, point: Vector| {
                body.is_some_and(|body| solid_at(body.mesh(), point))
            };
            let Some((beyond, hit)) = [near, HALF_GAP_MM + near].into_iter().find_map(|aside| {
                let hit = parts
                    .iter()
                    .rposition(|(body, _)| within(*body, point(aside, near)))?;
                Some((aside, hit))
            }) else {
                continue;
            };
            let Some((list, (body, placement))) = cuts.get_mut(hit).zip(parts.get(hit).copied())
            else {
                continue;
            };
            let stand = if beyond > near {
                let (mut air, mut metal) = (near, beyond);
                for _ in 0..16 {
                    let half = f64::midpoint(air, metal);
                    if within(body, point(half, near)) {
                        metal = half;
                    } else {
                        air = half;
                    }
                }
                to_step(metal)
            } else {
                0.0
            };
            let through = spec.size_mm.is_none()
                || !within(
                    body,
                    point(offset.max(stand) + near, placed.depth_mm + near),
                );
            let [open, across] = surfaces(spec.weld_type, &groove, &placed, stand, through);
            let Some(profile_mm) = (if at == 0 { open } else { across }) else {
                continue;
            };
            let [from, to] = [from, to].map(|p| along(p, away, stand));
            let Some(body) = body else { continue };
            let reach = profile_mm
                .iter()
                .fold([0.0, 0.0], |[x, y]: [f64; 2], p| [x.max(p[0]), y.max(p[1])]);
            let axis = tangent(from, to)?;
            let end = |at: Vector, out: Vector| {
                let past = past_end(body.mesh(), at, out, [away, *depth], reach);
                let kind = if past == at {
                    EdgeEnd::Straight
                } else {
                    EdgeEnd::Full
                };
                (to_local_point(placement, past).map(to_step), kind)
            };
            let (start_mm, start) = end(from, axis.map(|v| -v));
            let (end_mm, stop) = end(to, axis);
            let axis = tangent(start_mm, end_mm)?;
            let direction = |v: Vector| {
                let v = super::weld_joint::across(to_local_vector(placement, v), axis)?;
                // A part drawn square to its own axes keeps clean directions.
                let v = v.map(|v| if v.abs() < 1e-6 { 0.0 } else { v });
                super::weld_joint::across(v, axis)
            };
            list.push((
                start_mm,
                direction(away)?,
                EdgeCut {
                    shape: EdgeShape::Groove,
                    end_mm,
                    across: direction(*depth)?,
                    profile_mm,
                    ends: [start, stop],
                    owner: Some(weld),
                },
            ));
        }
    }
    Some(cuts)
}

/// A length to the thousandth of a millimetre: a stored mesh knows its corners no better.
fn to_step(v: f64) -> f64 {
    (v * 1e3).round() / 1e3 + 0.0
}

/// Whether a cut is the groove of some weld.
pub fn is_owned(record: &CutRecord) -> bool {
    record
        .edge
        .as_ref()
        .is_some_and(|edge| edge.owner.is_some())
}

/// The refusal to change the groove of a weld on its own.
pub(crate) fn owned() -> CommandError {
    CommandError::new(
        ErrorCode::DependencyConflict,
        "operation_id",
        "the groove belongs to a weld; change or delete the weld",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::command::evaluate_plate;

    fn plate(contour: &[[f64; 2]]) -> AuthoredPlate {
        AuthoredPlate {
            id: ElementId::parse("019a7bf0-0000-7000-8000-000000000005").unwrap(),
            name: "Plate".into(),
            contour_points_mm: contour.iter().map(|[x, y]| [*x, *y, 0.0]).collect(),
            thickness_mm: 10.0,
            thickness_side: None,
            corners: Vec::new(),
            placement: Placement::IDENTITY,
            material: None,
            class: 0,
            holes_mm: Vec::new(),
            hole_records: Vec::new(),
            cuts: Vec::new(),
            bends: Vec::new(),
        }
    }

    #[test]
    fn every_shape_is_cut_from_a_straight_and_a_slanting_edge() {
        let straight = plate(&[[0.0, 0.0], [100.0, 0.0], [100.0, 50.0], [0.0, 50.0]]);
        let slanting = plate(&[[0.0, 0.0], [137.3, 41.7], [101.9, 133.1], [7.7, 95.3]]);
        for part in [straight, slanting] {
            let body = evaluate_plate(&part).unwrap().solid;
            let [from, to] = [part.contour_points_mm[0], part.contour_points_mm[1]];
            for shape in EdgeShape::CHAMFERS {
                for end in [EdgeEnd::Full, EdgeEnd::Straight, EdgeEnd::Bevelled(9.0)] {
                    let command = ChamferEdge {
                        target_id: part.id,
                        operation_id: OpId::parse("019a7bf0-0000-7000-8000-000000000009").unwrap(),
                        points_mm: [
                            along(along(from, sub(to, from), 0.2), [0.0, 0.0, 1.0], 10.0),
                            along(along(from, sub(to, from), 0.8), [0.0, 0.0, 1.0], 10.0),
                        ],
                        first_face: None,
                        shape,
                        distances_mm: [4.0, 6.0],
                        ends: [end; 2],
                    };
                    let done = chamfer_edge(&command, &body, Some(&part), None, &|_| false, 0);
                    let CutTarget::Plate(cut) = done.unwrap().target else {
                        panic!("a plate stays a plate");
                    };
                    let after = evaluate_plate(&cut).map(|b| b.solid.volume_mm3());
                    let taken = body.volume_mm3() - after.unwrap();
                    let area = match shape {
                        EdgeShape::Straight => 12.0,
                        EdgeShape::Square => 24.0,
                        EdgeShape::Round => 24.0 * (1.0 - std::f64::consts::FRAC_PI_4),
                        _ => 24.0 * std::f64::consts::FRAC_PI_4,
                    };
                    let whole = dot(sub(to, from), sub(to, from)).sqrt();
                    let length = if end == EdgeEnd::Full {
                        whole
                    } else {
                        0.6 * whole
                    };
                    match end {
                        EdgeEnd::Bevelled(_) => {
                            assert!(taken < area * length && taken > area * (length - 27.0));
                        }
                        // The ends of a slanting edge are not square to it.
                        _ => assert!((taken / (area * length) - 1.0).abs() < 0.05),
                    }
                }
            }
        }
    }
}
