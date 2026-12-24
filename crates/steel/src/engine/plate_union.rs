// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The union of two plate contours in one plane, for combining two plates into one.
//!
//! Both outlines are simple polygons. Every edge is split where the other outline crosses or
//! touches it, so both outlines share their meeting points exactly. An edge piece is kept when
//! its midpoint lies outside the other outline; a piece both outlines share is kept once when
//! the two run the same way (overlapping plates) and dropped when they run opposite ways (two
//! plates touching along an edge). The kept pieces chain into the outline of the union. A union
//! of several pieces or with a hole is refused: a plate is one outline.

/// Squared distance below which two contour points are the same point (millimetres squared).
const SAME_POINT_MM2: f64 = 1e-12;

/// Distance below which a point lies on an edge (millimetres).
const ON_EDGE_MM: f64 = 1e-7;

fn cross(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn area2(polygon: &[[f64; 2]]) -> f64 {
    polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .map(|(p, q)| p[0] * q[1] - q[0] * p[1])
        .sum()
}

fn same(a: [f64; 2], b: [f64; 2]) -> bool {
    let (dx, dy) = (a[0] - b[0], a[1] - b[1]);
    dx * dx + dy * dy <= SAME_POINT_MM2
}

fn counter_clockwise(polygon: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut out = polygon.to_vec();
    if area2(&out) < 0.0 {
        out.reverse();
    }
    out
}

/// Where a point lies relative to a polygon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Inside,
    Outside,
    /// On an edge running the same way as the probe edge (`true`) or the opposite way.
    Boundary(bool),
}

fn distance_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (fx, fy) = (a[0] + dx * t - p[0], a[1] + dy * t - p[1]);
    (fx * fx + fy * fy).sqrt()
}

fn place(point: [f64; 2], direction: [f64; 2], polygon: &[[f64; 2]]) -> Place {
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        if distance_to_segment(point, *a, *b) <= ON_EDGE_MM {
            let along = (b[0] - a[0]) * direction[0] + (b[1] - a[1]) * direction[1];
            return Place::Boundary(along > 0.0);
        }
    }
    let mut inside = false;
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        if (a[1] > point[1]) != (b[1] > point[1]) {
            let x = a[0] + (point[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if point[0] < x {
                inside = !inside;
            }
        }
    }
    if inside {
        Place::Inside
    } else {
        Place::Outside
    }
}

/// The points where segment `a..b` meets segment `c..d`: one crossing point, or the ends of a
/// collinear overlap.
fn meetings(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let denominator = r[0] * s[1] - r[1] * s[0];
    let scale = (r[0].abs() + r[1].abs()) * (s[0].abs() + s[1].abs());
    if denominator.abs() > 1e-12 * scale {
        let q = [c[0] - a[0], c[1] - a[1]];
        let t = (q[0] * s[1] - q[1] * s[0]) / denominator;
        let u = (q[0] * r[1] - q[1] * r[0]) / denominator;
        if (-1e-12..=1.0 + 1e-12).contains(&t) && (-1e-12..=1.0 + 1e-12).contains(&u) {
            out.push([a[0] + r[0] * t, a[1] + r[1] * t]);
        }
        return out;
    }
    // Parallel: the other segment's ends that lie on this one (and this one's on the other).
    for p in [c, d] {
        if distance_to_segment(p, a, b) <= ON_EDGE_MM {
            out.push(p);
        }
    }
    for p in [a, b] {
        if distance_to_segment(p, c, d) <= ON_EDGE_MM {
            out.push(p);
        }
    }
    out
}

/// The outline split at every point where the other outline meets it; the points are snapped
/// to existing vertices so both outlines use the same coordinates.
fn split(polygon: &[[f64; 2]], other: &[[f64; 2]], shared: &mut Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    let snap = |p: [f64; 2], shared: &mut Vec<[f64; 2]>| -> [f64; 2] {
        if let Some(found) = shared.iter().find(|q| same(**q, p)) {
            return *found;
        }
        shared.push(p);
        p
    };
    let mut out = Vec::new();
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let start = snap(*a, shared);
        let mut points: Vec<[f64; 2]> = Vec::new();
        for (c, d) in other.iter().zip(other.iter().cycle().skip(1)) {
            for p in meetings(*a, *b, *c, *d) {
                points.push(p);
            }
        }
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        points.sort_by(|p, q| {
            let tp = (p[0] - a[0]) * dx + (p[1] - a[1]) * dy;
            let tq = (q[0] - a[0]) * dx + (q[1] - a[1]) * dy;
            tp.total_cmp(&tq)
        });
        out.push(start);
        for p in points {
            let p = snap(p, shared);
            if out.last().is_some_and(|last| same(*last, p)) || same(p, *b) || same(p, *a) {
                continue;
            }
            out.push(p);
        }
    }
    out
}

/// The union outline of two simple polygons, counter-clockwise without collinear points, or
/// `None` when the union is not one outline without holes (apart, or touching at a point only,
/// or enclosing a hole).
pub fn union(first: &[[f64; 2]], second: &[[f64; 2]]) -> Option<Vec<[f64; 2]>> {
    let a = counter_clockwise(first);
    let b = counter_clockwise(second);
    if a.len() < 3 || b.len() < 3 {
        return None;
    }
    let mut shared: Vec<[f64; 2]> = Vec::new();
    let a = split(&a, &b, &mut shared);
    let b = split(&b, &a, &mut shared);
    let mut kept: Vec<([f64; 2], [f64; 2])> = Vec::new();
    let mut met = false;
    for (polygon, other, first_outline) in [(&a, &b, true), (&b, &a, false)] {
        for (p, q) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
            if same(*p, *q) {
                continue;
            }
            let mid = [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0];
            let direction = [q[0] - p[0], q[1] - p[1]];
            match place(mid, direction, other) {
                Place::Outside => kept.push((*p, *q)),
                Place::Boundary(true) => {
                    met = true;
                    if first_outline {
                        kept.push((*p, *q));
                    }
                }
                Place::Boundary(false) | Place::Inside => met = true,
            }
        }
    }
    if !met {
        return None;
    }
    // Chain the kept pieces into one loop.
    let mut ring: Vec<[f64; 2]> = Vec::new();
    let (first_start, mut cursor) = *kept.first()?;
    ring.push(first_start);
    let mut used = vec![false; kept.len()];
    if let Some(flag) = used.first_mut() {
        *flag = true;
    }
    while !same(cursor, first_start) {
        let mut next: Option<usize> = None;
        for (index, (start, _)) in kept.iter().enumerate() {
            if !used.get(index).copied().unwrap_or(true) && same(*start, cursor) {
                if next.is_some() {
                    // Two ways on: the outlines touch at a point; not one plate outline.
                    return None;
                }
                next = Some(index);
            }
        }
        let index = next?;
        if let Some(flag) = used.get_mut(index) {
            *flag = true;
        }
        ring.push(cursor);
        cursor = kept.get(index)?.1;
    }
    if used.iter().any(|u| !u) {
        return None;
    }
    let n = ring.len();
    let simplified: Vec<[f64; 2]> = (0..n)
        .filter_map(|i| {
            let (prev, here, next) = (
                ring.get((i + n - 1) % n)?,
                ring.get(i)?,
                ring.get((i + 1) % n)?,
            );
            let scale = (here[0] - prev[0]).abs()
                + (here[1] - prev[1]).abs()
                + (next[0] - here[0]).abs()
                + (next[1] - here[1]).abs();
            (cross(*prev, *here, *next).abs() > 1e-12 * scale * scale).then_some(*here)
        })
        .collect();
    (simplified.len() >= 3 && area2(&simplified) > 0.0).then_some(simplified)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    #[test]
    fn two_plates_touching_along_an_edge_make_one_rectangle() {
        let u = union(&rect(0.0, 0.0, 100.0, 50.0), &rect(100.0, 0.0, 200.0, 50.0)).unwrap();
        assert_eq!(u.len(), 4);
        assert!((area2(&u) / 2.0 - 10_000.0).abs() < 1e-9);
    }

    #[test]
    fn overlapping_plates_make_an_l() {
        let u = union(&rect(0.0, 0.0, 100.0, 20.0), &rect(0.0, 0.0, 20.0, 100.0)).unwrap();
        assert_eq!(u.len(), 6);
        assert!((area2(&u) / 2.0 - (2000.0 + 2000.0 - 400.0)).abs() < 1e-9);
    }

    #[test]
    fn a_partial_edge_contact_gives_a_stepped_outline() {
        let u = union(
            &rect(0.0, 0.0, 100.0, 100.0),
            &rect(100.0, 25.0, 150.0, 75.0),
        )
        .unwrap();
        assert_eq!(u.len(), 8);
        assert!((area2(&u) / 2.0 - 12_500.0).abs() < 1e-9);
    }

    #[test]
    fn apart_or_point_touching_plates_are_refused() {
        assert!(union(&rect(0.0, 0.0, 10.0, 10.0), &rect(20.0, 0.0, 30.0, 10.0)).is_none());
        assert!(union(&rect(0.0, 0.0, 10.0, 10.0), &rect(10.0, 10.0, 20.0, 20.0)).is_none());
    }

    #[test]
    fn a_plate_inside_another_leaves_the_outer_outline() {
        let u = union(&rect(0.0, 0.0, 100.0, 100.0), &rect(10.0, 10.0, 20.0, 20.0));
        // Fully inside: nothing of the inner outline is kept and the outer one closes alone.
        assert_eq!(u.map(|u| u.len()), Some(4));
    }
}
