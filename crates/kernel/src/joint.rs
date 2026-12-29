// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The lines along which two closed bodies meet, with the open space beside each line.
//!
//! A weld lies in the corner between two parts. This module finds those corners: the straight
//! lines where the surfaces of the two bodies meet and, around each line, the sectors that hold
//! neither body and have one body on each side. The two directions that bound such a sector run
//! along the two surfaces, so a caller knows where material can be laid without a guess about
//! which part stands on which.
//!
//! Surfaces that touch are found with a tolerance that only absorbs coordinate rounding. Two flat
//! faces that look at each other across a fit-up gap meet as well: one body is moved up to the
//! other to find the lines, and each line is then put back on the surface that runs on past the
//! joint. A flat end that stands on a curved surface (a rib on a round tube) touches it on one line only
//! and leaves a wedge at its edges; it is moved on until those edges reach the surface, which gives
//! the lines there. When none of this gives a line, the caller's contact tolerance is tried, so parts modelled
//! with a small overlap or not quite parallel still meet. Whether a sector holds a body is decided by the exact
//! point classification of the kernel.

use crate::contact::{
    ContactError, segment_cross, segment_dot, segment_lerp, segment_sub, segment_unit,
    transverse_segment,
};
use crate::exact::Predicates;
use crate::intersect::{Side, Tri, classify_point};
use crate::spatial::{Aabb, BoxIndex, IndexError};
use crate::topology::Limits;
use crate::trimesh::TriMesh;

/// Most raw surface segments one joint may have.
const MAX_SEGMENTS: usize = 8192;
/// The tolerance of the first pass: rounding of stored single-precision meshes.
const ROUNDING_MM: f64 = 0.01;
/// Two surface directions closer than this angle are one direction (about one degree).
const SAME_DIRECTION_RAD: f64 = 0.0175;
/// How far from opposite the normals of two faces across a gap may be (the sine of the angle).
const PARALLEL: f64 = 1e-4;
/// Most different gaps one pair of bodies may have.
const MAX_GAPS: usize = 64;
/// The cosine under which two face normals look at each other: up to 60 degrees from opposite.
const FACING: f64 = -0.5;
/// A flat end is bounded by edges sharper than this (the cosine of 30 degrees between the normals);
/// a facet of a curved surface meets its neighbours at less.
const SHARP: f64 = 0.866;
/// How far past the surface a flat end is moved, so that its edges are clearly inside.
const SINK_MM: f64 = 0.5;
/// How many gaps deep the space under a flat end still belongs to its wedge; a surface further off
/// is another part of the body, which the end only happens to look at.
const WEDGE_GAPS: f64 = 4.0;
/// How many places along one edge of a flat end the distance to the surface is measured at.
const EDGE_SAMPLES: usize = 9;

/// One straight line where two bodies meet, with one open sector beside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointEdge {
    /// The ends of the line in millimetres.
    pub points: [[f64; 3]; 2],
    /// Unit directions perpendicular to the line that bound the open sector: along the surface
    /// of the first body, then along the surface of the second.
    pub legs: [[f64; 3]; 2],
    /// Unit direction perpendicular to the line that runs into the joint between the two bodies:
    /// along the surface where they touch, the middle of their overlap or of the gap.
    pub inward: [f64; 3],
    /// The angle of the open sector between the two legs, in radians, in `(0, 2π)`.
    pub angle_rad: f64,
}

impl JointEdge {
    /// The length of the line.
    pub fn length_mm(&self) -> f64 {
        let [from, to] = self.points;
        let d = segment_sub(to, from);
        segment_dot(d, d).sqrt()
    }

    /// The unit direction from the line into the middle of the open sector.
    pub fn outward(&self) -> Option<[f64; 3]> {
        let [from, to] = self.points;
        let tangent = segment_unit(segment_sub(to, from))?;
        let [first, second] = self.legs;
        // The sector is walked from one leg to the other the way that takes `angle_rad`; the sum
        // of the legs would point into the material of a reflex sector and vanish on a flat one.
        let turned = segment_cross(tangent, first);
        let ahead = if segment_dot(turned, second) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let way = if self.angle_rad <= std::f64::consts::PI {
            ahead
        } else {
            -ahead
        };
        let (sine, cosine) = (self.angle_rad / 2.0).sin_cos();
        segment_unit(combine(first, cosine, turned, way * sine))
    }
}

fn combine([ax, ay, az]: [f64; 3], s: f64, [bx, by, bz]: [f64; 3], t: f64) -> [f64; 3] {
    [ax * s + bx * t, ay * s + by * t, az * s + bz * t]
}

/// The raw segments of one line: the shared direction, a point on it and the covered intervals
/// with the surface normals that produced them.
struct Line {
    origin: [f64; 3],
    axis: [f64; 3],
    spans: Vec<(f64, f64, [[f64; 3]; 2])>,
}

impl Line {
    fn at(&self, s: f64) -> [f64; 3] {
        combine(self.origin, 1.0, self.axis, s)
    }

    /// Whether a point lies on the line within `reach`.
    fn near(&self, point: [f64; 3], reach: f64) -> bool {
        let d = segment_sub(point, self.origin);
        let off = segment_cross(d, self.axis);
        segment_dot(off, off) <= reach * reach
    }

    fn along(&self, point: [f64; 3]) -> f64 {
        segment_dot(segment_sub(point, self.origin), self.axis)
    }
}

fn triangles(mesh: &TriMesh) -> Result<Vec<Tri>, ContactError> {
    (0..mesh.triangles().len())
        .map(|t| mesh.triangle_points(t).ok_or(ContactError::Range))
        .collect()
}

/// The lines where two closed bodies in one frame meet, each with an open sector that has one
/// body on each side. Flat faces up to `gap_mm` apart that look at each other meet across the gap,
/// and so does a flat end whose edges are up to `gap_mm` off a curved surface.
/// Empty when the bodies do not meet that way nor within `tolerance_mm`.
///
/// The result is ordered by the lines' first appearance and is the same for the same meshes.
pub fn joint_edges(
    a: &TriMesh,
    b: &TriMesh,
    tolerance_mm: f64,
    gap_mm: f64,
    limits: Limits,
) -> Result<Vec<JointEdge>, ContactError> {
    let (a, b) = (triangles(a)?, triangles(b)?);
    let mut edges = edges_within(&a, &b, ROUNDING_MM, limits)?;
    for gap in gaps(&a, &b, gap_mm, limits)? {
        edges.extend(edges_across(&a, &b, &gap, limits)?);
    }
    for (carrier, standing, swapped) in [(&a, &b, false), (&b, &a, true)] {
        for end in ends_off_surface(carrier, standing, gap_mm, limits)? {
            let found = edges_around(carrier, standing, &end, limits)?;
            if found.is_empty() {
                continue;
            }
            // These lines are the whole outline of the end; a piece found where the end happens to
            // touch the surface would repeat it or run under it.
            edges.retain(|edge| !edge.points.iter().all(|point| end.covers(*point)));
            edges.extend(found.into_iter().map(|mut edge| {
                if swapped {
                    edge.legs.reverse();
                }
                edge
            }));
        }
    }
    if edges.is_empty() && tolerance_mm.is_finite() && tolerance_mm > ROUNDING_MM {
        return edges_within(&a, &b, tolerance_mm, limits);
    }
    Ok(edges)
}

/// Two parallel faces looking at each other: the plane of the first body's face and how far in
/// front of it the second body's face is.
struct Gap {
    normal: [f64; 3],
    plane: f64,
    width_mm: f64,
}

/// The different gaps up to `gap_mm` between flat faces of the two bodies.
fn gaps(a: &[Tri], b: &[Tri], gap_mm: f64, limits: Limits) -> Result<Vec<Gap>, ContactError> {
    let mut found: Vec<Gap> = Vec::new();
    if !gap_mm.is_finite() || gap_mm <= ROUNDING_MM {
        return Ok(found);
    }
    let normal = |[p, q, r]: Tri| segment_unit(segment_cross(segment_sub(q, p), segment_sub(r, p)));
    for (first, second) in near_pairs(a, b, gap_mm, limits)? {
        let (Some(n), Some(other)) = (normal(first), normal(second)) else {
            continue;
        };
        let skew = segment_cross(n, other);
        if segment_dot(n, other) >= 0.0 || segment_dot(skew, skew) > PARALLEL * PARALLEL {
            continue;
        }
        let ([on_first, ..], [on_second, ..]) = (first, second);
        let plane = segment_dot(on_first, n);
        let width_mm = segment_dot(on_second, n) - plane;
        if width_mm <= ROUNDING_MM || width_mm > gap_mm {
            continue;
        }
        let known = found.iter().any(|gap| {
            segment_dot(gap.normal, n) > 1.0 - PARALLEL
                && (gap.plane - plane).abs() <= ROUNDING_MM
                && (gap.width_mm - width_mm).abs() <= ROUNDING_MM
        });
        if !known {
            if found.len() == MAX_GAPS {
                return Err(ContactError::Index(IndexError::PairCap));
            }
            found.push(Gap {
                normal: n,
                plane,
                width_mm,
            });
        }
    }
    Ok(found)
}

/// The lines where the two bodies meet across one gap.
fn edges_across(
    a: &[Tri],
    b: &[Tri],
    gap: &Gap,
    limits: Limits,
) -> Result<Vec<JointEdge>, ContactError> {
    let moved: Vec<Tri> = b
        .iter()
        .map(|tri| tri.map(|point| combine(point, 1.0, gap.normal, -gap.width_mm)))
        .collect();
    let mut edges = edges_within(a, &moved, ROUNDING_MM, limits)?;
    // The move may also have brought other surfaces together: only this face counts.
    edges.retain(|edge| {
        let on_face = |point: [f64; 3]| {
            (segment_dot(point, gap.normal) - gap.plane).abs() <= 2.0 * ROUNDING_MM
        };
        edge.points.iter().all(|point| on_face(*point))
            && segment_dot(edge.inward, gap.normal).abs() <= SAME_DIRECTION_RAD
    });
    for edge in &mut edges {
        // The surface that runs on past the joint carries the line; flush faces share it.
        let [first, second] = edge.legs;
        // The leg that turns less from the face of the joint is that surface.
        let turn = |leg| segment_dot(leg, edge.inward);
        let lead = turn(second) - turn(first);
        let back = if lead > SAME_DIRECTION_RAD {
            0.0
        } else if lead < -SAME_DIRECTION_RAD {
            gap.width_mm
        } else {
            gap.width_mm / 2.0
        };
        edge.points = edge
            .points
            .map(|point| combine(point, 1.0, gap.normal, back));
    }
    Ok(edges)
}

/// A flat end of the standing body, facing a surface it is not parallel to.
struct FlatEnd {
    /// The outward normal of the end, towards the surface.
    normal: [f64; 3],
    plane: f64,
    /// How far the end is moved along its normal so that its edges are inside the other body.
    sink_mm: f64,
    /// The box of the end where it is and where it is moved to.
    reach: Aabb,
    outline: Vec<[[f64; 3]; 2]>,
}

impl FlatEnd {
    /// Whether a point lies between the end and the place it is moved to.
    fn covers(&self, point: [f64; 3]) -> bool {
        let ahead = segment_dot(point, self.normal) - self.plane;
        (-2.0 * ROUNDING_MM..=self.sink_mm + 2.0 * ROUNDING_MM).contains(&ahead)
            && Aabb::from_points([point]).is_some_and(|at| self.reach.overlaps(&at))
    }

    /// Puts a line found around the moved end on the outline of the end where it is: a face that
    /// is not square to the end, such as a cut corner, has shifted its line and lengthened the
    /// lines it bounds. `None` for a line that belongs to no side of the outline.
    fn seated(&self, points: [[f64; 3]; 2]) -> Option<[[f64; 3]; 2]> {
        // The step within the plane of the end from a point to a side, with its length.
        let step = |point: [f64; 3], [from, to]: [[f64; 3]; 2]| {
            let ahead = segment_dot(point, self.normal) - self.plane;
            let foot = combine(point, 1.0, self.normal, -ahead);
            let side = segment_sub(to, from);
            let length = segment_dot(side, side);
            let share = if length > 0.0 {
                (segment_dot(segment_sub(foot, from), side) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let step = segment_sub(segment_lerp(from, to, share), foot);
            (step, segment_dot(step, step).sqrt())
        };
        let (off, steps) = self
            .outline
            .iter()
            .map(|side| {
                let [(first, a), (second, b)] = points.map(|point| step(point, *side));
                (a.max(b), [first, second])
            })
            .min_by(|p, q| p.0.total_cmp(&q.0))?;
        let [from, to] = points;
        let [first, second] = steps;
        (off <= 2.0 * self.sink_mm).then(|| {
            [
                combine(from, 1.0, first, 1.0),
                combine(to, 1.0, second, 1.0),
            ]
        })
    }
}

fn normal_of([p, q, r]: Tri) -> Option<[f64; 3]> {
    segment_unit(segment_cross(segment_sub(q, p), segment_sub(r, p)))
}

/// The flat ends of `standing` whose edges are up to `gap_mm` off a surface of `carrier` that is
/// curved or inclined under them.
fn ends_off_surface(
    carrier: &[Tri],
    standing: &[Tri],
    gap_mm: f64,
    limits: Limits,
) -> Result<Vec<FlatEnd>, ContactError> {
    let mut ends: Vec<FlatEnd> = Vec::new();
    if !gap_mm.is_finite() || gap_mm <= ROUNDING_MM {
        return Ok(ends);
    }
    // The planes of the standing body that look at an inclined face, with the faces they look at.
    let mut planes: Vec<([f64; 3], f64, Vec<Tri>)> = Vec::new();
    for (under, over) in near_pairs(carrier, standing, gap_mm, limits)? {
        let (Some(m), Some(n)) = (normal_of(under), normal_of(over)) else {
            continue;
        };
        if segment_dot(m, n) >= FACING {
            continue;
        }
        let plane = segment_dot(over[0], n);
        match planes.iter_mut().find(|(normal, offset, _)| {
            segment_dot(*normal, n) > 1.0 - PARALLEL * PARALLEL
                && (offset - plane).abs() <= ROUNDING_MM
        }) {
            Some((_, _, faces)) => {
                if !faces.contains(&under) {
                    faces.push(under);
                }
            }
            None => planes.push((n, plane, vec![under])),
        }
    }
    for (normal, plane, faces) in planes {
        let parallel = |face: Tri| {
            normal_of(face).is_none_or(|m| {
                let skew = segment_cross(m, normal);
                segment_dot(skew, skew) <= PARALLEL * PARALLEL
            })
        };
        if faces.iter().all(|face| parallel(*face)) {
            continue;
        }
        let Some(outline) = sharp_outline(standing, normal, plane) else {
            continue;
        };
        // The largest distance decides; where a parallel face is the furthest, the end stands on
        // that face and the inclined ones only rise beside it.
        let mut furthest: Option<(f64, bool)> = None;
        // A skew face beside the end, such as a cut corner, comes near the surface with one edge
        // only; the end itself has most of its outline there.
        let (mut near_mm, mut whole_mm) = (0.0, 0.0);
        // Where the wedge opens wider than the gap no weld bridges it, and the pieces beside
        // that place would be stubs.
        let mut too_wide = false;
        for [from, to] in &outline {
            let side = segment_sub(*to, *from);
            let piece_mm = segment_dot(side, side).sqrt() / EDGE_SAMPLES as f64;
            for step in 0..EDGE_SAMPLES {
                let share = (step as f64 + 0.5) / EDGE_SAMPLES as f64;
                let at = segment_lerp(*from, *to, share);
                let hit = faces
                    .iter()
                    .filter_map(|face| {
                        let away = distance_along(at, normal, *face)?;
                        (away <= gap_mm).then(|| (away, !parallel(*face)))
                    })
                    .min_by(|p, q| p.0.total_cmp(&q.0));
                whole_mm += piece_mm;
                if hit.is_some() {
                    near_mm += piece_mm;
                } else {
                    too_wide |= carrier.iter().any(|face| {
                        normal_of(*face).is_some_and(|m| segment_dot(m, normal) < FACING)
                            && distance_along(at, normal, *face)
                                .is_some_and(|away| away <= WEDGE_GAPS * gap_mm)
                    });
                }
                if let Some(hit) = hit
                    && furthest.is_none_or(|known| hit.0 > known.0)
                {
                    furthest = Some(hit);
                }
            }
        }
        let Some((away, true)) = furthest else {
            continue;
        };
        if away <= ROUNDING_MM || too_wide || near_mm < whole_mm / 2.0 {
            continue;
        }
        let sink_mm = away + SINK_MM;
        let reach = Aabb::from_points(
            outline
                .iter()
                .flatten()
                .flat_map(|point| [*point, combine(*point, 1.0, normal, sink_mm)]),
        )
        .and_then(|reach| reach.inflated(2.0 * ROUNDING_MM))
        .ok_or(ContactError::Range)?;
        if ends.len() == MAX_GAPS {
            return Err(ContactError::Index(IndexError::PairCap));
        }
        ends.push(FlatEnd {
            normal,
            plane,
            sink_mm,
            reach,
            outline,
        });
    }
    Ok(ends)
}

/// The outline of the flat face of a body on one plane; `None` when a neighbouring face continues
/// it smoothly, so it is a facet of a curved surface and not an end.
fn sharp_outline(body: &[Tri], normal: [f64; 3], plane: f64) -> Option<Vec<[[f64; 3]; 2]>> {
    let on_plane = |tri: &Tri| {
        tri.iter()
            .all(|point| (segment_dot(*point, normal) - plane).abs() <= ROUNDING_MM)
            && normal_of(*tri).is_some_and(|n| segment_dot(n, normal) > SHARP)
    };
    let (face, rest): (Vec<Tri>, Vec<Tri>) = body.iter().copied().partition(on_plane);
    let sides = |[p, q, r]: Tri| [[p, q], [q, r], [r, p]];
    let inner: Vec<_> = face.iter().flat_map(|tri| sides(*tri)).collect();
    let outline: Vec<_> = inner
        .iter()
        .filter(|[from, to]| !inner.contains(&[*to, *from]))
        .copied()
        .collect();
    let smooth = rest.iter().any(|tri| {
        normal_of(*tri).is_some_and(|n| segment_dot(n, normal) > SHARP)
            && sides(*tri)
                .iter()
                .any(|[from, to]| outline.contains(&[*to, *from]))
    });
    (!outline.is_empty() && !smooth).then_some(outline)
}

/// How far a point is from a triangle along a direction; `None` when it does not look at it.
fn distance_along(from: [f64; 3], toward: [f64; 3], [p, q, r]: Tri) -> Option<f64> {
    let (one, two) = (segment_sub(q, p), segment_sub(r, p));
    let side = segment_cross(toward, two);
    let scale = segment_dot(one, side);
    if scale.abs() < f64::EPSILON {
        return None;
    }
    let offset = segment_sub(from, p);
    let u = segment_dot(offset, side) / scale;
    let turned = segment_cross(offset, one);
    let v = segment_dot(toward, turned) / scale;
    let away = segment_dot(two, turned) / scale;
    // A little over the edge still counts: neighbouring triangles share it.
    (u >= -1e-9 && v >= -1e-9 && u + v <= 1.0 + 1e-9 && away >= -ROUNDING_MM).then_some(away)
}

/// The lines around a flat end on the surface it stands off, with the leg along the carrier first.
fn edges_around(
    carrier: &[Tri],
    standing: &[Tri],
    end: &FlatEnd,
    limits: Limits,
) -> Result<Vec<JointEdge>, ContactError> {
    let moved: Vec<Tri> = standing
        .iter()
        .map(|tri| tri.map(|point| combine(point, 1.0, end.normal, end.sink_mm)))
        .collect();
    let mut edges = edges_within(carrier, &moved, ROUNDING_MM, limits)?;
    edges.retain_mut(|edge| {
        // Not where the moved end itself cuts the surface, nor on the far side of a thin wall.
        let ahead = edge
            .points
            .map(|point| segment_dot(point, end.normal) - end.plane);
        let inside = ahead
            .iter()
            .all(|d| (-2.0 * ROUNDING_MM..=end.sink_mm + 2.0 * ROUNDING_MM).contains(d));
        let cut = ahead.iter().all(|d| *d >= end.sink_mm - 2.0 * ROUNDING_MM);
        let outside = edge
            .outward()
            .is_some_and(|out| segment_dot(out, end.normal) < 0.0);
        if !inside || cut || !outside {
            return false;
        }
        let Some(points) = end.seated(edge.points) else {
            return false;
        };
        edge.points = points;
        // Under the end, the joint runs along the surface it stands on.
        let [along, _] = edge.legs;
        edge.inward = along.map(|x| -x);
        edge.length_mm() > ROUNDING_MM
    });
    Ok(edges)
}

/// The triangle pairs of the two bodies whose boxes come within `reach_mm`.
fn near_pairs(
    a: &[Tri],
    b: &[Tri],
    reach_mm: f64,
    limits: Limits,
) -> Result<Vec<(Tri, Tri)>, ContactError> {
    let boxed = |tri: &Tri| -> Result<Aabb, ContactError> {
        Aabb::from_points(tri.iter().copied()).ok_or(ContactError::Range)
    };
    let boxes = a.iter().map(boxed).collect::<Result<Vec<_>, _>>()?;
    let index =
        BoxIndex::build(&boxes, limits.max_index_nodes, || false).map_err(ContactError::Index)?;
    let mut remaining = usize::try_from(limits.max_candidate_pairs).unwrap_or(usize::MAX);
    let mut pairs = Vec::new();
    for tb in b {
        let query = boxed(tb)?.inflated(reach_mm).ok_or(ContactError::Range)?;
        let candidates = index
            .overlapping(&query, remaining)
            .map_err(ContactError::Index)?;
        remaining = remaining
            .checked_sub(candidates.len())
            .ok_or(ContactError::Index(IndexError::PairCap))?;
        for candidate in candidates {
            let ta = a.get(candidate as usize).ok_or(ContactError::Range)?;
            pairs.push((*ta, *tb));
        }
    }
    Ok(pairs)
}

fn edges_within(
    a: &[Tri],
    b: &[Tri],
    eps_mm: f64,
    limits: Limits,
) -> Result<Vec<JointEdge>, ContactError> {
    let reach = 2.0 * eps_mm;
    // Far enough from the line to leave the gap the tolerance bridges, near enough to stay
    // inside a thin wall.
    let probe_mm = if eps_mm > ROUNDING_MM {
        4.0 * eps_mm
    } else {
        0.2
    };
    let mut edges = Vec::new();
    let mut preds = Predicates::new(limits.max_exact_predicates);
    for line in lines(a, b, eps_mm, reach, limits)? {
        let mut cuts: Vec<f64> = line
            .spans
            .iter()
            .flat_map(|&(low, high, _)| [low, high])
            .collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|next, kept| *next - *kept <= reach);
        let mut open: Vec<JointEdge> = Vec::new();
        for pair in cuts.windows(2) {
            let &[low, high] = pair else { continue };
            let middle = (low + high) / 2.0;
            let normals: Vec<[f64; 3]> = line
                .spans
                .iter()
                .filter(|&&(from, to, _)| from <= middle && middle <= to)
                .flat_map(|&(_, _, normals)| normals)
                .collect();
            if normals.is_empty() {
                continue;
            }
            let found = open_sectors(&mut preds, a, b, &line, middle, &normals, probe_mm)?;
            for (legs, inward, angle_rad) in found {
                let points = [line.at(low), line.at(high)];
                // The piece continues an edge that ends where it starts with the same sector.
                let continued = open.iter_mut().find(|edge| {
                    line.along(edge.points[1]) >= low - reach && same_legs(edge.legs, legs)
                });
                match continued {
                    Some(edge) => edge.points[1] = points[1],
                    None => open.push(JointEdge {
                        points,
                        legs,
                        inward,
                        angle_rad,
                    }),
                }
            }
        }
        edges.extend(open);
    }
    Ok(edges)
}

fn same_legs(first: [[f64; 3]; 2], second: [[f64; 3]; 2]) -> bool {
    first
        .iter()
        .zip(&second)
        .all(|(p, q)| segment_dot(*p, *q) >= SAME_DIRECTION_RAD.cos())
}

/// Collects the shared segments of all triangle pairs, grouped by the line they lie on.
fn lines(
    a: &[Tri],
    b: &[Tri],
    eps_mm: f64,
    reach: f64,
    limits: Limits,
) -> Result<Vec<Line>, ContactError> {
    let mut segments = Vec::new();
    for (ta, tb) in near_pairs(a, b, eps_mm, limits)? {
        if let Some(segment) = transverse_segment(ta, tb, eps_mm) {
            if segments.len() == MAX_SEGMENTS {
                return Err(ContactError::Index(IndexError::PairCap));
            }
            segments.push(segment);
        }
    }
    // The longest segments give the most exact directions, so they found the lines.
    let length = |points: &[[f64; 3]; 2]| {
        let d = segment_sub(points[1], points[0]);
        segment_dot(d, d)
    };
    segments.sort_by(|p, q| length(&q.points).total_cmp(&length(&p.points)));
    let mut lines: Vec<Line> = Vec::new();
    for segment in segments {
        let [from, to] = segment.points;
        let Some(axis) = segment_unit(segment_sub(to, from)) else {
            continue;
        };
        let known = lines
            .iter()
            .position(|line| line.near(from, reach) && line.near(to, reach));
        let line = match known {
            Some(at) => lines.get_mut(at).ok_or(ContactError::Range)?,
            None => {
                lines.push(Line {
                    origin: from,
                    axis,
                    spans: Vec::new(),
                });
                lines.last_mut().ok_or(ContactError::Range)?
            }
        };
        let (s, t) = (line.along(from), line.along(to));
        line.spans.push((s.min(t), s.max(t), segment.normals));
    }
    Ok(lines)
}

/// The legs, the direction into the joint and the angle of one open sector.
type Sector = ([[f64; 3]; 2], [f64; 3], f64);

/// The open sectors around a line at one place: which of the sectors between the surface
/// directions hold neither body and have the first body on one side and the second on the other.
fn open_sectors(
    preds: &mut Predicates,
    a: &[Tri],
    b: &[Tri],
    line: &Line,
    along: f64,
    normals: &[[f64; 3]],
    probe_mm: f64,
) -> Result<Vec<Sector>, ContactError> {
    use std::f64::consts::TAU;
    let Some(first) = normals.first() else {
        return Ok(Vec::new());
    };
    // A frame across the line; the normals are perpendicular to it up to rounding.
    let Some(e1) = segment_unit(segment_cross(*first, line.axis)) else {
        return Ok(Vec::new());
    };
    let e2 = segment_cross(line.axis, e1);
    let mut angles: Vec<f64> = Vec::new();
    for normal in normals {
        let surface = segment_cross(line.axis, *normal);
        let angle = segment_dot(surface, e2).atan2(segment_dot(surface, e1));
        for candidate in [
            angle.rem_euclid(TAU),
            (angle + std::f64::consts::PI).rem_euclid(TAU),
        ] {
            let known = angles.iter().any(|kept| {
                let apart = (kept - candidate).rem_euclid(TAU);
                apart.min(TAU - apart) <= SAME_DIRECTION_RAD
            });
            if !known {
                angles.push(candidate);
            }
        }
    }
    angles.sort_by(f64::total_cmp);
    let direction = |angle: f64| {
        let (sine, cosine) = angle.sin_cos();
        combine(e1, cosine, e2, sine)
    };
    let centre = line.at(along);
    // Each sector with its start, its width and which bodies fill it.
    let mut sectors: Vec<(f64, f64, bool, bool)> = Vec::new();
    for (at, &start) in angles.iter().enumerate() {
        let end = angles
            .get(at + 1)
            .copied()
            .unwrap_or_else(|| angles.first().copied().unwrap_or(start) + TAU);
        let width = end - start;
        let toward = direction(start + width / 2.0);
        let in_a = holds(preds, a, centre, toward, probe_mm)?;
        let in_b = holds(preds, b, centre, toward, probe_mm)?;
        // A direction with the same filling on both sides bounds nothing.
        match sectors.last_mut() {
            Some(last) if (last.2, last.3) == (in_a, in_b) => last.1 += width,
            _ => sectors.push((start, width, in_a, in_b)),
        }
    }
    if sectors.len() > 1
        && let (Some(&head), Some(&tail)) = (sectors.first(), sectors.last())
        && (head.2, head.3) == (tail.2, tail.3)
    {
        sectors.pop();
        if let Some(head) = sectors.first_mut() {
            *head = (tail.0, tail.1 + head.1, head.2, head.3);
        }
    }
    let mut found = Vec::new();
    let count = sectors.len();
    for (at, &(start, width, in_a, in_b)) in sectors.iter().enumerate() {
        if in_a || in_b || count < 2 {
            continue;
        }
        let (Some(before), Some(after)) = (
            sectors.get((at + count - 1) % count),
            sectors.get((at + 1) % count),
        ) else {
            continue;
        };
        let (from, to) = (direction(start), direction(start + width));
        // Walking on from the open sector, the body met first ends and the other one begins
        // where the two meet; inside an overlap or a gap the middle of it is taken.
        let first_is_a = after.2;
        let (mut first_ends, mut other_begins) = (None, None);
        let mut angle = start + width;
        for step in 1..count {
            let Some(sector) = sectors.get((at + step) % count) else {
                continue;
            };
            let (first, other) = if first_is_a {
                (sector.2, sector.3)
            } else {
                (sector.3, sector.2)
            };
            if other && other_begins.is_none() {
                other_begins = Some(angle);
            }
            angle += sector.1;
            if first {
                first_ends = Some(angle);
            }
        }
        let (Some(ends), Some(begins)) = (first_ends, other_begins) else {
            continue;
        };
        let inward = direction((ends + begins) / 2.0);
        if before.2 && after.3 {
            found.push(([from, to], inward, width));
        } else if before.3 && after.2 {
            found.push(([to, from], inward, width));
        }
    }
    Ok(found)
}

/// Whether a body fills the space beside `centre` in one direction. A probe that lands on a
/// surface is moved closer; one that never decides counts as empty.
fn holds(
    preds: &mut Predicates,
    body: &[Tri],
    centre: [f64; 3],
    toward: [f64; 3],
    probe_mm: f64,
) -> Result<bool, ContactError> {
    for share in [1.0, 0.83, 0.61] {
        let far = combine(centre, 1.0, toward, probe_mm);
        match classify_point(preds, body, segment_lerp(centre, far, share))? {
            Side::Inside => return Ok(true),
            Side::Outside => return Ok(false),
            Side::OnSurface | Side::Unresolved => {}
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box as a closed mesh, with every vertex passed through `place`.
    fn block(min: [f64; 3], max: [f64; 3], place: impl Fn([f64; 3]) -> [f64; 3]) -> TriMesh {
        let mut vertices = Vec::new();
        for z in [min[2], max[2]] {
            for (x, y) in [
                (min[0], min[1]),
                (max[0], min[1]),
                (max[0], max[1]),
                (min[0], max[1]),
            ] {
                vertices.push(place([x, y, z]));
            }
        }
        let triangles = [
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        TriMesh::from_buffers(&vertices, &triangles).unwrap()
    }

    fn same(p: [f64; 3]) -> [f64; 3] {
        p
    }

    fn edges(a: &TriMesh, b: &TriMesh) -> Vec<JointEdge> {
        joint_edges(a, b, 0.5, 3.0, Limits::DEFAULT).unwrap()
    }

    fn close(a: [f64; 3], b: [f64; 3], within: f64) -> bool {
        a.iter().zip(b).all(|(p, q)| (p - q).abs() <= within)
    }

    fn base() -> TriMesh {
        block([-100.0, -200.0, -20.0], [100.0, 200.0, 0.0], same)
    }

    #[test]
    fn a_standing_plate_gives_a_right_corner_on_each_of_its_four_sides() {
        let rib = block([-5.0, -100.0, 0.0], [5.0, 100.0, 80.0], same);
        let found = edges(&base(), &rib);
        assert_eq!(found.len(), 4, "{found:?}");
        for edge in &found {
            assert!((edge.angle_rad - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
            // The first leg runs along the base away from the rib, the second up the rib.
            assert!(edge.legs[0][2].abs() < 1e-9);
            assert!(close(edge.legs[1], [0.0, 0.0, 1.0], 1e-9));
            let middle = segment_lerp(edge.points[0], edge.points[1], 0.5);
            assert!(segment_dot(middle, edge.legs[0]) > 0.0);
            assert!(edge.outward().unwrap()[2] > 0.7);
            // The joint runs under the rib, straight away from the open side.
            assert!((segment_dot(edge.inward, edge.legs[0]) + 1.0).abs() < 1e-9);
        }
        let mut lengths: Vec<_> = found.iter().map(JointEdge::length_mm).collect();
        lengths.sort_by(f64::total_cmp);
        for (length, expected) in lengths.iter().zip([10.0, 10.0, 200.0, 200.0]) {
            assert!((length - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn two_plates_end_to_end_are_flush_on_every_side() {
        let left = block([-100.0, 0.0, 0.0], [0.0, 200.0, 10.0], same);
        let right = block([0.0, 0.0, 0.0], [100.0, 200.0, 10.0], same);
        let found = edges(&left, &right);
        assert_eq!(found.len(), 4, "{found:?}");
        for edge in &found {
            assert!((edge.angle_rad - std::f64::consts::PI).abs() < 1e-9);
        }
        let up = found
            .iter()
            .find(|e| e.outward().unwrap()[2] > 0.99)
            .unwrap();
        assert!((up.length_mm() - 200.0).abs() < 1e-6);
        assert!((up.points[0][2] - 10.0).abs() < 1e-9);
        assert!(close(up.inward, [0.0, 0.0, -1.0], 1e-9));
    }

    #[test]
    fn a_rotated_joint_and_a_small_gap_or_overlap_give_the_same_lines() {
        let (sine, cosine) = 0.6_f64.sin_cos();
        let (sine2, cosine2) = 1.1_f64.sin_cos();
        let turn = |[x, y, z]: [f64; 3]| {
            let (x, y) = (x * cosine - y * sine, x * sine + y * cosine);
            let (y, z) = (y * cosine2 - z * sine2, y * sine2 + z * cosine2);
            [x + 1234.5, y - 987.6, z + 4321.0]
        };
        for lift in [0.0, 0.3, -0.3] {
            let a = block([-100.0, -200.0, -20.0], [100.0, 200.0, 0.0], turn);
            let b = block([-5.0, -100.0, lift], [5.0, 100.0, 80.0], turn);
            let found = edges(&a, &b);
            assert_eq!(found.len(), 4, "lift {lift}: {found:?}");
            let total: f64 = found.iter().map(JointEdge::length_mm).sum();
            assert!((total - 420.0).abs() < 1e-3, "lift {lift}: {total}");
        }
    }

    #[test]
    fn a_fit_up_gap_is_bridged_from_the_surface_that_runs_on() {
        for gap in [1.0, 2.0, 3.0] {
            let rib = block([-5.0, -100.0, gap], [5.0, 100.0, 80.0], same);
            // Whichever body comes first, the line lies on the base, never in the air.
            for found in [edges(&base(), &rib), edges(&rib, &base())] {
                assert_eq!(found.len(), 4, "{gap}: {found:?}");
                for edge in &found {
                    assert!((edge.angle_rad - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
                    assert!(edge.points.iter().all(|point| point[2].abs() < 1e-9));
                }
                let total: f64 = found.iter().map(JointEdge::length_mm).sum();
                assert!((total - 420.0).abs() < 1e-6);
            }
        }
        let rib = block([-5.0, -100.0, 3.1], [5.0, 100.0, 80.0], same);
        assert!(edges(&base(), &rib).is_empty());
    }

    #[test]
    fn a_lap_has_corners_on_opposite_faces_and_apart_bodies_have_none() {
        let lower = block([0.0, 0.0, 0.0], [100.0, 50.0, 10.0], same);
        let upper = block([60.0, 0.0, 10.0], [160.0, 50.0, 20.0], same);
        let corners: Vec<_> = edges(&lower, &upper)
            .into_iter()
            .filter(|e| e.angle_rad < 2.0)
            .collect();
        assert_eq!(corners.len(), 2, "{corners:?}");
        let (p, q) = (corners[0].outward().unwrap(), corners[1].outward().unwrap());
        assert!((segment_dot(p, q) + 1.0).abs() < 1e-9);
        let far = block([60.0, 0.0, 15.0], [160.0, 50.0, 25.0], same);
        assert!(edges(&lower, &far).is_empty());
    }

    #[test]
    fn a_part_flush_with_an_edge_is_flush_there_and_a_corner_elsewhere() {
        // The rib stands at the end of the base: its outer face continues the base's end face.
        let rib = block([90.0, -100.0, 0.0], [100.0, 100.0, 80.0], same);
        let found = edges(&base(), &rib);
        let flat = found
            .iter()
            .filter(|e| (e.angle_rad - std::f64::consts::PI).abs() < 1e-6)
            .count();
        assert_eq!((found.len(), flat), (4, 1), "{found:?}");
    }

    #[test]
    fn a_crossing_part_has_corners_on_both_faces_it_passes() {
        let through = block([-5.0, -100.0, -90.0], [5.0, 100.0, 80.0], same);
        assert_eq!(edges(&base(), &through).len(), 8);
    }
}
