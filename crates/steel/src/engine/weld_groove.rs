// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The groove of a groove weld (A15): how it lies in the joint, how deep it goes and the
//! cross-section it is filled with.
//!
//! Two parts meet edge to edge (the open sector beside the line is flat) or one stands on the
//! other (the sector is a corner). Edge to edge both edges can be prepared; in a corner only the
//! part that stands can, because the surface of the other one runs on past the joint. The groove
//! always goes in along the face where the parts touch, so the thickness it can fill is the
//! distance to the joint line on the other side of that face.

use crate::model::command::{Groove, WeldGroove, WeldRun, WeldSpec, WeldType};
use beamcraft_kernel::joint::JointEdge;

use super::weld_joint::{across, along, dot, sub, tangent};

type Vector = [f64; 3];

/// A flat sector: from 160 to 200 degrees.
const FLAT: std::ops::RangeInclusive<f64> =
    160.0 * std::f64::consts::PI / 180.0..=200.0 * std::f64::consts::PI / 180.0;
/// The sharpest corner a groove is prepared in: 20 degrees.
const SHARPEST: f64 = 20.0 * std::f64::consts::PI / 180.0;
/// The cosine above which a direction runs along another.
const ALONG: f64 = 0.94;
/// The cosine above which two lines are the two sides of one face.
const PARALLEL: f64 = 0.98;
/// How far out of the plane of the face its other line may lie, in millimetres.
const PLANE_MM: f64 = 1.0;
/// The shallowest groove that holds a weld, in millimetres.
const MIN_DEPTH_MM: f64 = 0.5;
/// Straight pieces of a round root.
const ROOT_PIECES: u32 = 8;

/// How a groove lies on one joint line.
#[derive(Debug, Clone, Copy)]
struct Lie {
    /// Along the surface of the prepared part.
    opening: Vector,
    /// Into the joint.
    depth: Vector,
    /// Whether the parts meet edge to edge.
    flat: bool,
}

/// How a groove of this type lies on a joint line; `None` where it cannot be made.
fn lie(edge: &JointEdge, weld_type: WeldType) -> Option<Lie> {
    let [from, to] = edge.points;
    let axis = tangent(from, to)?;
    let depth = across(edge.inward, axis)?;
    let [main, secondary] = edge.legs;
    if FLAT.contains(&edge.angle_rad) {
        // Edge to edge: a single prepared edge is the one of the secondary part.
        return Some(Lie {
            opening: across(along(secondary, depth, -dot(secondary, depth)), axis)?,
            depth,
            flat: true,
        });
    }
    if weld_type.prepares_both() || !(SHARPEST..*FLAT.start()).contains(&edge.angle_rad) {
        return None;
    }
    // In a corner one surface runs on past the joint, straight against the way in.
    let [on_main, on_secondary] = [main, secondary].map(|leg| -dot(leg, depth));
    let standing = if on_main >= on_secondary {
        secondary
    } else {
        main
    };
    (on_main.max(on_secondary) > ALONG).then_some(Lie {
        opening: across(standing, axis)?,
        depth,
        flat: false,
    })
}

/// The thickness of the face behind a joint line: the distance to the nearest line on its other
/// side, and the place of that line in `edges`.
fn thickness(edge: &JointEdge, edges: &[JointEdge]) -> Option<(f64, usize)> {
    let [from, to] = edge.points;
    let axis = tangent(from, to)?;
    let depth = across(edge.inward, axis)?;
    let length = edge.length_mm();
    edges
        .iter()
        .enumerate()
        .filter_map(|(at, other)| {
            let [start, end] = other.points;
            if dot(tangent(start, end)?, axis).abs() < PARALLEL
                || dot(other.inward, depth) > -PARALLEL
            {
                return None;
            }
            let (s, e) = (dot(sub(start, from), axis), dot(sub(end, from), axis));
            let shared = s.max(e).min(length) - s.min(e).max(0.0);
            // Half of the shorter line, so a line that only starts beside this one is not its
            // other side.
            if shared <= 0.5 * length.min((e - s).abs()) {
                return None;
            }
            let middle = along(start, sub(end, start), 0.5);
            let off = sub(middle, from);
            let deep = dot(off, depth);
            let aside = sub(along(off, axis, -dot(off, axis)), depth.map(|x| x * deep));
            (deep > MIN_DEPTH_MM && dot(aside, aside) <= PLANE_MM * PLANE_MM).then_some((deep, at))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// Whether two lines share an end.
fn joined(a: &JointEdge, b: &JointEdge) -> bool {
    a.points.iter().any(|p| {
        b.points.iter().any(|q| {
            let d = sub(*p, *q);
            dot(d, d) <= 0.05 * 0.05
        })
    })
}

/// The lines a groove weld of this type can lie on.
///
/// The short end of a strip of contact is left out: seen from there the "thickness" is the length
/// of the strip, and the welds along its sides already fill it.
pub(super) fn usable(edges: &[JointEdge], weld_type: WeldType) -> Vec<&JointEdge> {
    let sized: Vec<(&JointEdge, Option<f64>)> = edges
        .iter()
        .filter(|edge| lie(edge, weld_type).is_some())
        .map(|edge| (edge, thickness(edge, edges).map(|(deep, _)| deep)))
        .collect();
    sized
        .iter()
        .filter(|(edge, own)| {
            let Some(own) = own.filter(|own| *own > edge.length_mm() + PLANE_MM) else {
                return true;
            };
            let [from, to] = edge.points;
            let Some(axis) = tangent(from, to) else {
                return false;
            };
            !sized.iter().any(|(side, thick)| {
                thick.is_some_and(|thick| thick < own)
                    && dot(side.inward, axis).abs() > ALONG
                    && joined(edge, side)
            })
        })
        .map(|(edge, _)| *edge)
        .collect()
}

/// Why a joint line cannot take the groove a weld asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unfit {
    /// Full penetration, and the thickness is not known there.
    NoThickness,
    /// The root face leaves no groove.
    TooThin,
}

/// The groove of a weld on a joint line, with its two directions. `chosen` are the lines the weld
/// takes: where it also takes the other side of the face, each side goes half way.
pub(super) fn on_edge(
    edge: &JointEdge,
    edges: &[JointEdge],
    chosen: &[&JointEdge],
    spec: &WeldSpec,
    groove: &Groove,
) -> Result<([Vector; 2], WeldGroove), Unfit> {
    let lie = lie(edge, spec.weld_type).ok_or(Unfit::NoThickness)?;
    let share = thickness(edge, edges).map(|(deep, at)| {
        let both = edges.get(at).is_some_and(|other| chosen.contains(&other));
        let share = if both { 0.5 } else { 1.0 };
        (deep * share, groove.root_face_mm * share)
    });
    let (depth_mm, root_face_mm) = match (spec.size_mm, share) {
        // A depth past the material there ends with the material.
        (Some(size), share) => (share.map_or(size, |(deep, _)| size.min(deep)), 0.0),
        (None, Some(share)) => share,
        (None, None) => return Err(Unfit::NoThickness),
    };
    if depth_mm - root_face_mm < MIN_DEPTH_MM.min(depth_mm) {
        return Err(Unfit::TooThin);
    }
    let placed = WeldGroove {
        depth_mm,
        root_face_mm,
        root_start_mm: if lie.flat { -groove.gap_mm / 2.0 } else { 0.0 },
    };
    Ok(([lie.opening, lie.depth], placed))
}

/// The groove of a weld on a line that lies on no joint; only a given depth is known there.
pub(super) fn free(spec: &WeldSpec, groove: &Groove) -> Result<WeldGroove, Unfit> {
    Ok(WeldGroove {
        depth_mm: spec.size_mm.ok_or(Unfit::NoThickness)?,
        root_face_mm: 0.0,
        root_start_mm: -groove.gap_mm / 2.0,
    })
}

/// One prepared edge from the face down to the root: how far it stands off the edge of the root
/// gap, and how deep.
fn edge_profile(weld_type: WeldType, groove: &Groove, height: f64) -> Vec<[f64; 2]> {
    let slope = groove.slope_rad(weld_type);
    if !weld_type.has_radius() {
        return vec![[height * slope.tan(), 0.0], [0.0, height]];
    }
    let radius = groove.radius_mm;
    // The round root turns until it meets the slope, or the face when the groove is shallower.
    let at = |turn: f64| {
        let (sine, cosine) = turn.sin_cos();
        [radius * sine, height - radius + radius * cosine]
    };
    let to_slope = std::f64::consts::FRAC_PI_2 - slope;
    let to_face = ((radius - height) / radius).clamp(-1.0, 1.0).acos();
    let turn = to_slope.min(to_face);
    let mut points = Vec::new();
    let [aside, deep] = at(turn);
    if to_slope < to_face {
        points.push([aside + deep * slope.tan(), 0.0]);
        points.push([aside, deep]);
    } else {
        points.push([aside, 0.0]);
    }
    points.extend(
        (0..ROOT_PIECES)
            .rev()
            .map(|i| at(turn * f64::from(i) / f64::from(ROOT_PIECES))),
    );
    points
}

/// The cross-section of a groove weld as `[along the opening, into the joint]`, in order around
/// it.
pub(super) fn section(weld_type: WeldType, groove: &Groove, placed: &WeldGroove) -> Vec<[f64; 2]> {
    let WeldGroove {
        depth_mm: depth,
        root_face_mm,
        root_start_mm: start,
    } = *placed;
    let height = depth - root_face_mm;
    let end = start + groove.gap_mm;
    let square = || vec![[0.0, 0.0], [0.0, depth]];
    let side = |prepared: bool| {
        if !prepared || weld_type == WeldType::Square {
            return square();
        }
        let mut points = edge_profile(weld_type, groove, height);
        if groove.gap_mm > 0.0 && root_face_mm > 0.0 {
            points.push([0.0, depth]);
        }
        points
    };
    let far = side(true).into_iter().map(|[x, y]| [end + x, y]);
    let mut near = side(weld_type.prepares_both());
    if groove.gap_mm == 0.0 && !weld_type.prepares_both() {
        // Without a gap the weld ends where the two edges meet, above the root face.
        near = vec![[0.0, 0.0], [0.0, height]];
    }
    let near = near.into_iter().rev().map(|[x, y]| [start - x, y]);
    let mut points: Vec<[f64; 2]> = Vec::new();
    for point in far.chain(near) {
        let near = |other: &[f64; 2]| {
            other
                .iter()
                .zip(point)
                .all(|(a, b)| (a - b).abs() < beamcraft_model::limits::MIN_WELD_SEGMENT_MM)
        };
        if !points.last().is_some_and(near) && !points.first().is_some_and(near) {
            points.push(point);
        }
    }
    points
}

/// The surfaces the groove needs on the two edges, each as distances from the joint line away from
/// the other edge and into the joint: the edge along the opening, then the one across from it.
/// `None` for an edge that stays as it is. `stand` is how far the edge of the part already stands off the line; the distances are taken from
/// there. `through` says that the groove leaves no metal below it.
pub(super) fn surfaces(
    weld_type: WeldType,
    groove: &Groove,
    placed: &WeldGroove,
    stand: f64,
    through: bool,
) -> [Option<Vec<[f64; 2]>>; 2] {
    let depth = placed.depth_mm;
    let side = |prepared: bool, offset: f64| {
        // An edge that already stands at the root gap needs no cut there.
        let offset = offset - stand;
        let offset = if offset.abs() < 0.01 { 0.0 } else { offset };
        let mut points = if prepared && weld_type != WeldType::Square {
            let mut points = edge_profile(weld_type, groove, depth - placed.root_face_mm);
            if offset > 0.0 && placed.root_face_mm > 0.0 {
                points.push([0.0, depth]);
            }
            points
        } else if offset > 0.0 {
            vec![[0.0, 0.0], [0.0, depth]]
        } else {
            return None;
        };
        for [aside, _] in &mut points {
            *aside += offset;
        }
        if offset > 0.0 && !through {
            points.push([0.0, depth]);
        }
        if offset < 0.0 {
            // The edge stands further off than the root gap: only what reaches it is cut.
            let past = points.iter().position(|[aside, _]| *aside <= 0.0)?;
            let ([ax, ay], [bx, by]) = (*points.get(past.checked_sub(1)?)?, *points.get(past)?);
            points.truncate(past);
            points.push([0.0, ay + (by - ay) * ax / (ax - bx)]);
        }
        Some(points)
    };
    [
        side(true, placed.root_start_mm + groove.gap_mm),
        side(weld_type.prepares_both(), -placed.root_start_mm),
    ]
}

/// Whether the runs carry what their weld type needs: a groove for each segment of a groove weld
/// and none for a fillet.
pub(super) fn complete(weld_type: WeldType, runs: &[WeldRun]) -> bool {
    runs.iter().all(|run| {
        run.grooves.len()
            == if weld_type.is_groove() {
                run.legs.len()
            } else {
                0
            }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(points: &[[f64; 2]]) -> f64 {
        let next = points.iter().cycle().skip(1);
        points
            .iter()
            .zip(next)
            .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
            .sum::<f64>()
            .abs()
            / 2.0
    }

    fn placed(depth_mm: f64, root_face_mm: f64, root_start_mm: f64) -> WeldGroove {
        WeldGroove {
            depth_mm,
            root_face_mm,
            root_start_mm,
        }
    }

    #[test]
    fn sections_have_the_area_of_their_groove() {
        let groove = |gap_mm, root_face_mm, degrees: f64, radius_mm| Groove {
            gap_mm,
            root_face_mm,
            angle_rad: degrees.to_radians(),
            radius_mm,
            prepare: true,
        };
        let of = |weld_type, groove: &Groove, placed: &WeldGroove| {
            area(&section(weld_type, groove, placed))
        };
        let near = |found: f64, expected: f64| {
            assert!((found - expected).abs() < 1e-9, "{found} of {expected}");
        };
        let square = groove(3.0, 0.0, 0.0, 0.0);
        near(of(WeldType::Square, &square, &placed(8.0, 0.0, -1.5)), 24.0);
        // The slopes above the root face, and the gap through the whole depth.
        let v = groove(2.0, 1.0, 60.0, 0.0);
        let slopes = 9.0 * 9.0 * 30.0_f64.to_radians().tan();
        near(of(WeldType::V, &v, &placed(10.0, 1.0, -1.0)), slopes + 20.0);
        let closed = groove(0.0, 1.0, 60.0, 0.0);
        near(of(WeldType::V, &closed, &placed(10.0, 1.0, 0.0)), slopes);
        let bevel = groove(2.0, 0.0, 45.0, 0.0);
        near(of(WeldType::Bevel, &bevel, &placed(10.0, 0.0, 0.0)), 70.0);
        let bevel = groove(0.0, 2.0, 45.0, 0.0);
        near(of(WeldType::Bevel, &bevel, &placed(10.0, 2.0, 0.0)), 32.0);
        // A U is two J; its round root holds more than a V of the same slope.
        let u = groove(0.0, 0.0, 40.0, 6.0);
        let j = groove(0.0, 0.0, 20.0, 6.0);
        let one = of(WeldType::J, &j, &placed(12.0, 0.0, 0.0));
        near(of(WeldType::U, &u, &placed(12.0, 0.0, 0.0)), 2.0 * one);
        assert!(one > 72.0 * 20.0_f64.to_radians().tan());
        // Shallower than its radius only the round root is left.
        let shallow = section(WeldType::J, &j, &placed(3.0, 0.0, 0.0));
        assert!(
            shallow
                .iter()
                .all(|[x, y]| *x <= 6.0 && (0.0..=3.0).contains(y))
        );
        let segment = 36.0
            * (60.0_f64.to_radians() - 60.0_f64.to_radians().sin() * 60.0_f64.to_radians().cos())
            / 2.0;
        assert!((area(&shallow) - segment).abs() < 0.1);
    }
}
