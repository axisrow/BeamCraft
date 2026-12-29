// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The straight outer edges of a body, for operations that work along one (a chamfer).
//!
//! A mesh splits one straight edge of a body into pieces wherever a hole or a cut touches one of
//! its faces. The pieces between the same two faces are joined again here, so an edge is found
//! whole from any two points on it.

use crate::contact::{
    ContactError, contains, segment_cross, segment_dot, segment_sub, segment_unit,
};
use crate::topology::Limits;
use crate::trimesh::TriMesh;
use std::collections::BTreeMap;

type Vector = [f64; 3];

/// The cosine of the smallest turn between two faces that makes an edge: 20 degrees. The facets
/// of a round surface turn by less.
const SHARP: f64 = 0.94;
/// The cosine above which two directions are the same.
const SAME: f64 = 1.0 - 1e-8;
/// Two pieces of one edge closer than this are joined, in millimetres.
const JOIN_MM: f64 = 1e-3;
/// How far past an end the body is probed, in millimetres.
const PROBE_MM: f64 = 0.25;

/// A straight outer edge of a body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OuterEdge {
    /// Its two ends.
    pub points: [Vector; 2],
    /// The outward normals of the two faces that meet in it.
    pub normals: [Vector; 2],
    /// For each face, the unit direction in it square to the edge, away from the edge.
    pub legs: [Vector; 2],
    /// Whether the body runs on past each end, so the edge stops against more material.
    pub blocked: [bool; 2],
}

fn along(p: Vector, d: Vector, t: f64) -> Vector {
    let ([px, py, pz], [dx, dy, dz]) = (p, d);
    [px + dx * t, py + dy * t, pz + dz * t]
}

/// The outer edge of `mesh` that both points lie on within `within_mm`; `None` when there is
/// none. The nearest one is taken, and the faces are ordered by their normals so that the one
/// looking most along Z, then Y, then X comes first.
pub fn outer_edge(
    mesh: &TriMesh,
    points: [Vector; 2],
    within_mm: f64,
    limits: Limits,
) -> Result<Option<OuterEdge>, ContactError> {
    // The faces on each mesh edge: the normal, and a corner of the triangle off the edge.
    let mut sides: BTreeMap<(u32, u32), Vec<(Vector, Vector)>> = BTreeMap::new();
    for (at, corners) in mesh.triangles().iter().enumerate() {
        let [p, q, r] = mesh.triangle_points(at).ok_or(ContactError::Range)?;
        let Some(normal) = segment_unit(segment_cross(segment_sub(q, p), segment_sub(r, p))) else {
            continue;
        };
        let [a, b, c] = *corners;
        for (from, to, off) in [(a, b, r), (b, c, p), (c, a, q)] {
            sides
                .entry((from.min(to), from.max(to)))
                .or_default()
                .push((normal, off));
        }
    }
    let vertex = |id: u32| {
        usize::try_from(id)
            .ok()
            .and_then(|id| mesh.vertices().get(id).copied())
            .ok_or(ContactError::Range)
    };
    struct Piece {
        points: [Vector; 2],
        axis: Vector,
        normals: [Vector; 2],
    }
    let mut pieces = Vec::new();
    for ((from, to), normals) in sides {
        let [(first, _), (second, off)] = normals.as_slice() else {
            continue;
        };
        if segment_dot(*first, *second) > SHARP {
            continue;
        }
        let points = [vertex(from)?, vertex(to)?];
        let Some(axis) = segment_unit(segment_sub(points[1], points[0])) else {
            continue;
        };
        // An outer edge: the second face runs off behind the first one.
        if segment_dot(segment_sub(*off, points[0]), *first) >= 0.0 {
            continue;
        }
        let rank = |n: &Vector| {
            let [x, y, z] = n.map(|v| (v * 1e6).round());
            (z, y, x)
        };
        let normals = if rank(first) >= rank(second) {
            [*first, *second]
        } else {
            [*second, *first]
        };
        pieces.push(Piece {
            points,
            axis,
            normals,
        });
    }
    // The piece nearest to the middle of the two points among those whose line both lie on.
    let off_line = |piece: &Piece, point: Vector| {
        let d = segment_sub(point, piece.points[0]);
        let off = segment_cross(d, piece.axis);
        segment_dot(off, off).sqrt()
    };
    let middle = along(points[0], segment_sub(points[1], points[0]), 0.5);
    let off_piece = |piece: &Piece| {
        let length = segment_dot(segment_sub(piece.points[1], piece.points[0]), piece.axis);
        let t = segment_dot(segment_sub(middle, piece.points[0]), piece.axis).clamp(0.0, length);
        let d = segment_sub(middle, along(piece.points[0], piece.axis, t));
        segment_dot(d, d).sqrt()
    };
    let Some(seed) = pieces
        .iter()
        .filter(|piece| points.iter().all(|p| off_line(piece, *p) <= within_mm))
        .min_by(|a, b| off_piece(a).total_cmp(&off_piece(b)))
    else {
        return Ok(None);
    };
    let (origin, axis) = (seed.points[0], seed.axis);
    let at = |p: Vector| segment_dot(segment_sub(p, origin), axis);
    let mut spans: Vec<[f64; 2]> = pieces
        .iter()
        .filter(|piece| {
            segment_dot(piece.axis, axis).abs() > SAME
                && piece.points.iter().all(|p| off_line(seed, *p) <= JOIN_MM)
                && piece
                    .normals
                    .iter()
                    .zip(&seed.normals)
                    .all(|(a, b)| segment_dot(*a, *b) > SAME)
        })
        .map(|piece| {
            let [a, b] = piece.points.map(at);
            [a.min(b), a.max(b)]
        })
        .collect();
    spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut joined: Vec<[f64; 2]> = Vec::new();
    for span in spans {
        match joined.last_mut() {
            Some(last) if span[0] <= last[1] + JOIN_MM => last[1] = last[1].max(span[1]),
            _ => joined.push(span),
        }
    }
    let Some([low, high]) = joined.into_iter().find(|[low, high]| {
        points
            .iter()
            .all(|p| (low - within_mm..=high + within_mm).contains(&at(*p)))
    }) else {
        return Ok(None);
    };
    // Into each face, away from the edge: square to the edge and against the other normal.
    let leg = |own: Vector, other: Vector| {
        let d = segment_cross(own, axis);
        let d = if segment_dot(d, other) > 0.0 {
            d.map(|v| -v)
        } else {
            d
        };
        segment_unit(d)
    };
    let [first, second] = seed.normals;
    let (Some(one), Some(two)) = (leg(first, second), leg(second, first)) else {
        return Ok(None);
    };
    let ends = [along(origin, axis, low), along(origin, axis, high)];
    let Some(inward) = segment_unit(along(one, two, 1.0)) else {
        return Ok(None);
    };
    let near = PROBE_MM.min((high - low) / 4.0);
    let blocked = |end: Vector, way: f64| {
        contains(
            mesh,
            along(along(end, axis, way * near), inward, near / 8.0),
            limits,
        )
        .map(|found| found == Some(true))
    };
    Ok(Some(OuterEdge {
        points: ends,
        normals: seed.normals,
        legs: [one, two],
        blocked: [blocked(ends[0], -1.0)?, blocked(ends[1], 1.0)?],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Point2;
    use crate::profile::extrude;

    fn prism(outline: &[[f64; 2]], height: f64) -> TriMesh {
        let outline: Vec<Point2> = outline.iter().map(|[x, y]| Point2::new(*x, *y)).collect();
        TriMesh::from_blob(extrude(&outline, &[], height).unwrap().mesh().blob()).unwrap()
    }

    fn edge(mesh: &TriMesh, a: Vector, b: Vector) -> Option<OuterEdge> {
        outer_edge(mesh, [a, b], 0.5, Limits::DEFAULT).unwrap()
    }

    #[test]
    fn an_edge_is_found_whole_from_two_points_on_it() {
        let mesh = prism(
            &[[0.0, 0.0], [100.0, 0.0], [100.0, 40.0], [0.0, 40.0]],
            10.0,
        );
        let found = edge(&mesh, [20.0, 0.1, 10.0], [60.0, 0.0, 9.9]).unwrap();
        let [from, to] = found.points;
        assert_eq!((from[0].min(to[0]), from[0].max(to[0])), (0.0, 100.0));
        // The top face first; both legs run into their faces.
        assert_eq!(found.normals, [[0.0, 0.0, 1.0], [0.0, -1.0, 0.0]]);
        assert_eq!(found.legs, [[0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]);
        assert_eq!(found.blocked, [false, false]);
        assert_eq!(edge(&mesh, [20.0, 5.0, 10.0], [60.0, 5.0, 10.0]), None);
        assert_eq!(edge(&mesh, [20.0, 0.0, 10.0], [160.0, 0.0, 10.0]), None);
    }

    #[test]
    fn an_edge_against_more_material_is_blocked_and_an_inner_corner_is_none() {
        let mesh = prism(
            &[
                [0.0, 0.0],
                [100.0, 0.0],
                [100.0, 80.0],
                [60.0, 80.0],
                [60.0, 40.0],
                [0.0, 40.0],
            ],
            10.0,
        );
        let found = edge(&mesh, [10.0, 40.0, 10.0], [50.0, 40.0, 10.0]).unwrap();
        let blocked: Vec<bool> = found
            .points
            .iter()
            .zip(found.blocked)
            .filter(|(p, _)| p[0] > 59.0)
            .map(|(_, blocked)| blocked)
            .collect();
        assert_eq!(blocked, [true]);
        assert_eq!(found.blocked.iter().filter(|b| **b).count(), 1);
        assert_eq!(edge(&mesh, [60.0, 40.0, 2.0], [60.0, 40.0, 8.0]), None);
    }
}
