// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Prism cuts that the certified through-hole operations refuse, replayed as convex
//! subtractions (`beamcraft_kernel::ops::convex_subtract`).
//!
//! A cut record is a polygon footprint swept along an axis over a height range. The through
//! hole operations need the prism to pass through a prism-shaped body strictly inside its
//! outline. A cut that crosses the outline (a notch at a plate edge, a cope at a beam end),
//! ends inside material (a blind cut) or follows an earlier oblique cut is replayed here: the
//! footprint is split into convex pieces (ear clipping, then neighbouring triangles merged while
//! the union stays convex) and each piece's prism is subtracted in turn.

use beamcraft_kernel::ops::{Body, CapFamily, CutPlane, OpFailure, OpResult, convex_subtract};

/// Where a footprint lives: the footprint point `(a, b)` at height zero is
/// `origin + a * u + b * v`, the prism runs along `axis`, and the height `h(p) = height . p`
/// stays within `range` when one is given.
#[derive(Debug, Clone, Copy)]
pub struct PrismFrame {
    /// The footprint origin.
    pub origin: [f64; 3],
    /// The footprint `a` direction.
    pub u: [f64; 3],
    /// The footprint `b` direction.
    pub v: [f64; 3],
    /// The sweep direction.
    pub axis: [f64; 3],
    /// The height direction and the kept height range `[from, to]`.
    pub range: Option<([f64; 3], f64, f64)>,
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn cross2(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn area2(polygon: &[[f64; 2]]) -> f64 {
    polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .map(|(p, q)| p[0] * q[1] - q[0] * p[1])
        .sum()
}

/// Subtracts the prism of `polygon` (either winding) placed by `frame` from `body`, one convex
/// piece after another. `ordinal` names the caps. `None` when the footprint cannot be split
/// into convex pieces (it is not a simple polygon).
pub fn subtract_prism(
    body: &Body,
    polygon: &[[f64; 2]],
    frame: &PrismFrame,
    ordinal: u16,
) -> Option<Result<OpResult, OpFailure>> {
    let pieces = convex_pieces(polygon)?;
    subtract_pieces(body, &pieces, frame, &[], CapFamily::Through, ordinal)
}

/// Subtracts the prisms of convex polygons, which may overlap, one after another. `ends` are more
/// planes that bound each of them, normals pointing out; `family` and `ordinal` name the caps.
pub fn subtract_pieces(
    body: &Body,
    pieces: &[Vec<[f64; 2]>],
    frame: &PrismFrame,
    ends: &[CutPlane],
    family: CapFamily,
    ordinal: u16,
) -> Option<Result<OpResult, OpFailure>> {
    let mut current: Option<OpResult> = None;
    let mut missed: Option<OpFailure> = None;
    for (index, piece) in pieces.iter().enumerate() {
        let mut planes = prism_planes(piece, frame)?;
        planes.extend_from_slice(ends);
        let piece_index = u16::try_from(index).ok()?;
        let base = current.as_ref().map_or(body, OpResult::body);
        match convex_subtract(base, &planes, family, ordinal, piece_index) {
            Ok(result) => current = Some(result),
            // A piece that misses the body (its part of the footprint lies outside) is fine as
            // long as some piece cuts.
            Err(failure) if failure.code == beamcraft_kernel::ops::OpCode::OpNoEffect => {
                if failure.defect == beamcraft_kernel::ops::OpDefect::PlaneEmpty {
                    return Some(Err(failure));
                }
                missed = Some(failure);
            }
            Err(failure) => return Some(Err(failure)),
        }
    }
    match (current, missed) {
        (Some(result), _) => Some(Ok(result)),
        (None, Some(failure)) => Some(Err(failure)),
        (None, None) => None,
    }
}

/// The bounding planes of one convex piece's prism, normals pointing out of it.
fn prism_planes(piece: &[[f64; 2]], frame: &PrismFrame) -> Option<Vec<CutPlane>> {
    let place = |p: [f64; 2]| {
        add(
            frame.origin,
            add(scale(frame.u, p[0]), scale(frame.v, p[1])),
        )
    };
    let n = piece.len() as f64;
    let centre2 = piece
        .iter()
        .fold([0.0, 0.0], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n]);
    let centre = place(centre2);
    let mut planes = Vec::with_capacity(piece.len() + 2);
    for (p, q) in piece.iter().zip(piece.iter().cycle().skip(1)) {
        let (a, b) = (place(*p), place(*q));
        let edge = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let mut normal = cross(edge, frame.axis);
        let towards = [centre[0] - a[0], centre[1] - a[1], centre[2] - a[2]];
        if dot(normal, towards) > 0.0 {
            normal = scale(normal, -1.0);
        }
        if !normal.iter().all(|v| v.is_finite()) || dot(normal, normal) <= 0.0 {
            return None;
        }
        planes.push(CutPlane::new(a, normal));
    }
    if let Some((height, from, to)) = frame.range {
        let length = dot(height, height);
        if !(length > 0.0 && from < to) {
            return None;
        }
        planes.push(CutPlane::new(scale(height, to / length), height));
        planes.push(CutPlane::new(
            scale(height, from / length),
            scale(height, -1.0),
        ));
    }
    Some(planes)
}

/// Splits a simple polygon into convex pieces, counter-clockwise, without collinear vertices.
pub fn convex_pieces(polygon: &[[f64; 2]]) -> Option<Vec<Vec<[f64; 2]>>> {
    let mut points: Vec<[f64; 2]> = polygon.to_vec();
    let area = area2(&points);
    if !(area.is_finite() && area != 0.0) {
        return None;
    }
    if area < 0.0 {
        points.reverse();
    }
    let points = without_collinear(&points);
    if points.len() < 3 {
        return None;
    }
    if is_convex(&points) {
        return Some(vec![points]);
    }
    // Ear clipping into triangles of vertex indices.
    let mut remaining: Vec<usize> = (0..points.len()).collect();
    let mut triangles: Vec<Vec<usize>> = Vec::new();
    let at = |i: usize| points.get(i).copied();
    let mut guard = 0usize;
    while remaining.len() > 3 {
        guard += 1;
        if guard > points.len() * points.len() + 8 {
            return None;
        }
        let m = remaining.len();
        let mut clipped = false;
        for k in 0..m {
            let (ip, ic, inext) = (
                *remaining.get((k + m - 1) % m)?,
                *remaining.get(k)?,
                *remaining.get((k + 1) % m)?,
            );
            let (p, c, q) = (at(ip)?, at(ic)?, at(inext)?);
            if cross2(p, c, q) <= 0.0 {
                continue;
            }
            let blocked = remaining.iter().any(|&j| {
                j != ip
                    && j != ic
                    && j != inext
                    && at(j).is_some_and(|x| {
                        cross2(p, c, x) >= 0.0 && cross2(c, q, x) >= 0.0 && cross2(q, p, x) >= 0.0
                    })
            });
            if blocked {
                continue;
            }
            triangles.push(vec![ip, ic, inext]);
            remaining.remove(k);
            clipped = true;
            break;
        }
        if !clipped {
            return None;
        }
    }
    triangles.push(remaining);
    // Merge neighbours across shared edges while the union stays convex.
    let mut merged = true;
    while merged {
        merged = false;
        'search: for i in 0..triangles.len() {
            for j in (i + 1)..triangles.len() {
                let (a, b) = (triangles.get(i)?, triangles.get(j)?);
                if let Some(union) = join(a, b) {
                    let shape: Vec<[f64; 2]> = union.iter().filter_map(|k| at(*k)).collect();
                    if is_convex(&shape) {
                        if let Some(slot) = triangles.get_mut(i) {
                            *slot = union;
                        }
                        triangles.remove(j);
                        merged = true;
                        break 'search;
                    }
                }
            }
        }
    }
    Some(
        triangles
            .iter()
            .map(|piece| {
                let shape: Vec<[f64; 2]> = piece.iter().filter_map(|k| at(*k)).collect();
                without_collinear(&shape)
            })
            .collect(),
    )
}

/// The union of two counter-clockwise index cycles that share exactly one edge.
fn join(a: &[usize], b: &[usize]) -> Option<Vec<usize>> {
    let (n, m) = (a.len(), b.len());
    for i in 0..n {
        let (p, q) = (*a.get(i)?, *a.get((i + 1) % n)?);
        for j in 0..m {
            if *b.get(j)? == q && *b.get((j + 1) % m)? == p {
                // a from q around to p, then b from p around to q (exclusive of both).
                let mut out = Vec::with_capacity(n + m - 2);
                for k in 0..n {
                    out.push(*a.get((i + 1 + k) % n)?);
                }
                for k in 1..(m - 1) {
                    out.push(*b.get((j + 1 + k) % m)?);
                }
                return Some(out);
            }
        }
    }
    None
}

fn is_convex(points: &[[f64; 2]]) -> bool {
    let n = points.len();
    n >= 3
        && (0..n).all(|i| {
            match (
                points.get(i),
                points.get((i + 1) % n),
                points.get((i + 2) % n),
            ) {
                (Some(a), Some(b), Some(c)) => cross2(*a, *b, *c) >= 0.0,
                _ => false,
            }
        })
}

fn without_collinear(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let n = points.len();
    (0..n)
        .filter_map(|i| {
            let (a, b, c) = (
                points.get((i + n - 1) % n)?,
                points.get(i)?,
                points.get((i + 1) % n)?,
            );
            (cross2(*a, *b, *c) != 0.0).then_some(*b)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_l_shape_splits_into_two_convex_pieces() {
        let l = [
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [1.0, 1.0],
            [1.0, 2.0],
            [0.0, 2.0],
        ];
        let pieces = convex_pieces(&l).unwrap();
        assert_eq!(pieces.len(), 2);
        let total: f64 = pieces.iter().map(|p| area2(p) / 2.0).sum();
        assert!((total - 3.0).abs() < 1e-12);
        assert!(pieces.iter().all(|p| is_convex(p)));
    }

    #[test]
    fn a_clockwise_square_is_one_piece() {
        let square = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        let pieces = convex_pieces(&square).unwrap();
        assert_eq!(pieces.len(), 1);
        assert!(area2(&pieces[0]) > 0.0);
    }
}
