// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A07.1: outlines of the parametric section families and straight members of any section.
//!
//! [`outline`] turns an admitted `model::section::SectionShape` into a G05 profile (one
//! counter-clockwise outer contour and clockwise cavities) in the section plane, centred on the
//! centre of the section's bounding box: width along `X`, height along `Y`. Every family except
//! the tapered-flange ones has axis-aligned straight edges, so each corner is either sharp or a
//! quarter arc whose centre is `P - r*d1 + r*d2` (`d1`, `d2` the unit directions of the edges
//! into and out of the sharp corner `P`); concave root fillets and convex bends use the same
//! rule, and the inner and outer bends of a cold-formed section share their centre because the
//! inner polygon is the outer one offset by the thickness. The tapered-flange families have
//! inclined inner flange faces, so their root and toe fillets are arcs of less than a quarter
//! turn between a vertical and an oblique face, built from the exact face lines.
//!
//! Two representations come from one shape (owner decision of 2026-10-18):
//!
//! * [`Representation::Detailed`]: every radius is a quarter arc, approximated by a polygon with
//!   its vertices on the arc (the G05 deterministic trigonometry, [`detailed_arcs`] bound). The result
//!   is flagged approximated; F06 0.1.0 has no exact curves.
//! * [`Representation::Simplified`]: every radius is a sharp corner, and a circular hollow
//!   section is a coarse polygon. It is a lightweight stand-in, never used for quantities.
//!
//! [`section_member`] extrudes the outline along the member axis with G05 and maps it into the
//! F06 member frame (`geom::MemberFrame`, the same frame, roll and minima as
//! [`crate::kernel::straight_member`]), then certifies the closed single shell with G06 before sealing it.

use crate::kernel::member::{StraightMember, check_placement, locate, solid_length};
use crate::model::command::SectionPlacement;
use crate::model::section::{
    CustomSection, ParametricSection, SectionFamily, SectionShape, ToeArc,
};
use beamcraft_geom::tolerance::Tolerance;
use beamcraft_geom::{MemberFrame, Point3, RigidTransform};
use beamcraft_kernel::diagnostic::{Failure, Field};
use beamcraft_kernel::ops::{Body, OpFailure, OpField};
use beamcraft_kernel::profile::diagnostic::{ProfileCode, ProfileFailure};
use beamcraft_kernel::profile::{Cavity, CurveSpec, Point2, extrude};
use beamcraft_kernel::trimesh::TriMesh;
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;

/// Which outline of a section to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Representation {
    /// Every radius as an approximated arc: the default geometry and the source of quantities.
    Detailed,
    /// Sharp corners and a coarse circle: a lightweight view stand-in, not exact.
    Simplified,
}

/// Smallest sagitta bound of the detailed outline, in millimetres.
pub const DETAILED_MIN_SAGITTA_MM: f64 = 0.25;
/// Sagitta bound of the detailed outline relative to the radius (0.5 percent).
pub const DETAILED_RELATIVE_SAGITTA: f64 = 0.005;

/// Arc approximation of the detailed outline for a radius `r`: a sagitta bound of
/// `max(0.25 mm, 0.005 * r)`, with 16 to 128 edges per full turn.
///
/// The relative part keeps every circle at or below 32 edges per turn (`2*pi*sqrt(1/(8*0.005))`
/// is below 32), so a large hollow section stays within the first-slice layer budgets (U01: 1024
/// items per array, 64 KiB per layer). Quantities that need catalogue accuracy use the declared
/// section numbers, not the polygon.
pub fn detailed_arcs(radius_mm: f64) -> CurveSpec {
    CurveSpec {
        max_sagitta_mm: DETAILED_MIN_SAGITTA_MM.max(DETAILED_RELATIVE_SAGITTA * radius_mm),
        min_segments: 16,
        max_segments: 128,
    }
}

/// Edges per full turn of a circular hollow section in the simplified outline.
pub const SIMPLIFIED_CIRCLE_SEGMENTS: u64 = 16;

/// A section outline in the section plane, centred on its bounding box.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionOutline {
    /// Outer contour, counter-clockwise.
    pub outer: Vec<Point2>,
    /// Cavities, each clockwise.
    pub cavities: Vec<Cavity>,
    /// Bounding-box width along `X`, millimetres.
    pub width_mm: f64,
    /// Bounding-box height along `Y`, millimetres.
    pub height_mm: f64,
    /// Whether any curve of the section is replaced by a polygon (or dropped).
    pub approximated: bool,
    /// The chord-sagitta bound the detailed outline's arcs keep, in
    /// millimetres (`0.0` for an exactly polygonal outline; the simplified
    /// representation is coarser and carries no bound here).
    pub sagitta_bound_mm: f64,
}

/// Why a section could not be built: the failure of the stage that refused it.
#[derive(Debug, Clone, PartialEq)]
pub enum SectionFailure {
    /// The section values were refused before any point was generated.
    Shape(ErrorCode),
    /// The member axis, roll or frame was refused.
    Frame(Failure),
    /// G05 refused the outline or the extrusion.
    Profile(ProfileFailure),
    /// G06 refused the placed mesh.
    Body(OpFailure),
}

impl SectionFailure {
    /// The F04 code of the failure.
    pub fn f04_code(&self) -> ErrorCode {
        match self {
            Self::Shape(code) => *code,
            Self::Frame(f) => f
                .diagnostics()
                .next()
                .map_or(ErrorCode::UnsupportedGeometry, |d| d.code.f04_code()),
            Self::Profile(f) => f
                .diagnostics()
                .first()
                .map_or(ErrorCode::UnsupportedGeometry, |d| d.code.f04_code()),
            Self::Body(f) => f.code.f04_code(),
        }
    }
}

/// One corner of a sharp outline: its position and the radius of its arc (zero is sharp).
#[derive(Debug, Clone, Copy)]
struct Corner {
    x: f64,
    y: f64,
    r: f64,
}

const fn c(x: f64, y: f64, r: f64) -> Corner {
    Corner { x, y, r }
}

/// Unit axis direction from `a` to `b` of an axis-aligned edge, or `None` for a degenerate or
/// oblique edge (which no family generates).
fn axis(a: Corner, b: Corner) -> Option<(i8, i8)> {
    let sign = |v: f64| {
        if v > 0.0 {
            1
        } else if v < 0.0 {
            -1
        } else {
            0
        }
    };
    match (sign(b.x - a.x), sign(b.y - a.y)) {
        (0, 0) => None,
        (sx, 0) => Some((sx, 0)),
        (0, sy) => Some((0, sy)),
        _ => None,
    }
}

/// Quadrant index of a unit axis direction: `+X` 0, `+Y` 1, `-X` 2, `-Y` 3.
const fn quadrant(d: (i8, i8)) -> u64 {
    match d {
        (1, _) => 0,
        (_, 1) => 1,
        (-1, _) => 2,
        _ => 3,
    }
}

fn contour_failure() -> SectionFailure {
    SectionFailure::Shape(ErrorCode::InvalidArgument)
}

/// Traces a closed counter-clockwise (or clockwise) corner list into points, replacing every
/// corner of nonzero radius by a quarter arc of `n` edges per full turn (`n` a multiple of four).
fn trace(corners: &[Corner], n: u64) -> Result<Vec<Point2>, SectionFailure> {
    let len = corners.len();
    let mut out = Vec::with_capacity(len.saturating_mul(usize::try_from(n / 4 + 1).unwrap_or(1)));
    for i in 0..len {
        let at = |k: usize| corners.get(k % len).copied().ok_or_else(contour_failure);
        let (prev, p, next) = (at(i + len - 1)?, at(i)?, at(i + 1)?);
        if p.r == 0.0 {
            out.push(Point2::new(p.x, p.y));
            continue;
        }
        let d1 = axis(prev, p).ok_or_else(contour_failure)?;
        let d2 = axis(p, next).ok_or_else(contour_failure)?;
        let (d1x, d1y) = (f64::from(d1.0), f64::from(d1.1));
        let (d2x, d2y) = (f64::from(d2.0), f64::from(d2.1));
        let centre = (p.x - p.r * d1x + p.r * d2x, p.y - p.r * d1y + p.r * d2y);
        // The arc runs from direction -d2 to direction d1 about the centre: counter-clockwise
        // for a left turn, clockwise for a right turn.
        let left = d1x * d2y - d1y * d2x > 0.0;
        let quarter = n / 4;
        let start = quadrant((-d2.0, -d2.1)) * quarter;
        for step in 0..=quarter {
            let k = if left { start + step } else { start + n - step };
            let (cos, sin) = beamcraft_kernel::profile::unit_direction(k, n);
            out.push(Point2::new(centre.0 + p.r * cos, centre.1 + p.r * sin));
        }
    }
    out.dedup();
    Ok(out)
}

/// Reverses a counter-clockwise ring to clockwise, keeping the first point first.
fn reversed(ccw: Vec<Point2>) -> Vec<Point2> {
    let mut out = Vec::with_capacity(ccw.len());
    out.extend(ccw.first().copied());
    out.extend(ccw.iter().skip(1).rev().copied());
    out
}

fn shift(corners: &mut [Corner], width: f64, height: f64) {
    let (dx, dy) = (width / 2.0, height / 2.0);
    for corner in corners {
        corner.x -= dx;
        corner.y -= dy;
    }
}

fn circle(radius: f64, n: u64) -> Vec<Point2> {
    (0..n)
        .map(|k| {
            let (cos, sin) = beamcraft_kernel::profile::unit_direction(k, n);
            Point2::new(radius * cos, radius * sin)
        })
        .collect()
}

/// Edges per full turn for the largest radius of a section under [`detailed_arcs`].
fn segments_for(radius: f64) -> Result<u64, SectionFailure> {
    beamcraft_kernel::profile::choose_segments(radius, detailed_arcs(radius))
        .map(|(n, _)| u64::from(n))
        .map_err(SectionFailure::Profile)
}

/// The sharp corner list (in bounding-box coordinates) and size of a parametric family; the last
/// parameter's radius is already chosen by the caller.
fn corners(section: &ParametricSection) -> Result<(Vec<Corner>, f64, f64), SectionFailure> {
    let list = match (section.family(), section.values()) {
        (SectionFamily::IShape, &[h, b, tw, tf, r]) => {
            let (l, rt) = ((b - tw) / 2.0, (b + tw) / 2.0);
            let list = vec![
                c(0.0, 0.0, 0.0),
                c(b, 0.0, 0.0),
                c(b, tf, 0.0),
                c(rt, tf, r),
                c(rt, h - tf, r),
                c(b, h - tf, 0.0),
                c(b, h, 0.0),
                c(0.0, h, 0.0),
                c(0.0, h - tf, 0.0),
                c(l, h - tf, r),
                c(l, tf, r),
                c(0.0, tf, 0.0),
            ];
            (list, b, h)
        }
        (SectionFamily::Channel, &[h, b, tw, tf, r]) => {
            let list = vec![
                c(0.0, 0.0, 0.0),
                c(b, 0.0, 0.0),
                c(b, tf, 0.0),
                c(tw, tf, r),
                c(tw, h - tf, r),
                c(b, h - tf, 0.0),
                c(b, h, 0.0),
                c(0.0, h, 0.0),
            ];
            (list, b, h)
        }
        (SectionFamily::Angle, &[h, b, t, r]) => {
            let list = vec![
                c(0.0, 0.0, 0.0),
                c(b, 0.0, 0.0),
                c(b, t, 0.0),
                c(t, t, r),
                c(t, h, 0.0),
                c(0.0, h, 0.0),
            ];
            (list, b, h)
        }
        (SectionFamily::Rhs, &[h, b, _, r]) => {
            let list = vec![c(0.0, 0.0, r), c(b, 0.0, r), c(b, h, r), c(0.0, h, r)];
            (list, b, h)
        }
        (SectionFamily::PlainC, &[h, b, t, r]) => {
            let big = if r > 0.0 { r + t } else { 0.0 };
            let list = vec![
                c(0.0, 0.0, big),
                c(b, 0.0, 0.0),
                c(b, t, 0.0),
                c(t, t, r),
                c(t, h - t, r),
                c(b, h - t, 0.0),
                c(b, h, 0.0),
                c(0.0, h, big),
            ];
            (list, b, h)
        }
        (SectionFamily::LippedC, &[h, b, lip, t, r]) => {
            let big = if r > 0.0 { r + t } else { 0.0 };
            let list = vec![
                c(0.0, 0.0, big),
                c(b, 0.0, big),
                c(b, lip, 0.0),
                c(b - t, lip, 0.0),
                c(b - t, t, r),
                c(t, t, r),
                c(t, h - t, r),
                c(b - t, h - t, r),
                c(b - t, h - lip, 0.0),
                c(b, h - lip, 0.0),
                c(b, h, big),
                c(0.0, h, big),
            ];
            (list, b, h)
        }
        (SectionFamily::LippedZ, &[h, b, lip, t, r]) => {
            let big = if r > 0.0 { r + t } else { 0.0 };
            let w = 2.0 * b - t;
            let list = vec![
                c(0.0, lip, 0.0),
                c(0.0, 0.0, big),
                c(b, 0.0, big),
                c(b, h - t, r),
                c(w - t, h - t, r),
                c(w - t, h - lip, 0.0),
                c(w, h - lip, 0.0),
                c(w, h, big),
                c(b - t, h, big),
                c(b - t, t, r),
                c(t, t, r),
                c(t, lip, 0.0),
            ];
            (list, w, h)
        }
        (SectionFamily::Omega, &[h, b, brim, t, r]) => {
            let big = if r > 0.0 { r + t } else { 0.0 };
            let w = b + 2.0 * brim - 2.0 * t;
            let list = vec![
                c(0.0, 0.0, 0.0),
                c(brim, 0.0, big),
                c(brim, h - t, r),
                c(b + brim - 2.0 * t, h - t, r),
                c(b + brim - 2.0 * t, 0.0, big),
                c(w, 0.0, 0.0),
                c(w, t, 0.0),
                c(b + brim - t, t, r),
                c(b + brim - t, h, big),
                c(brim - t, h, big),
                c(brim - t, t, r),
                c(0.0, t, 0.0),
            ];
            (list, w, h)
        }
        _ => return Err(contour_failure()),
    };
    Ok(list)
}

/// One exact line of the tapered outline: an inner flange face `face_k*x + y = c`, in
/// bounding-box coordinates before the centring shift, with `f = sqrt(1 + k^2)` of its slope
/// magnitude and `empty_above` whether the empty side of the face is its positive side.
struct Face {
    c: f64,
    k: f64,
    f: f64,
    empty_above: bool,
}

impl Face {
    /// The y of a fillet centre at `x`: on the empty side of the face for a root fillet, on the
    /// material side (inside the flange) for a toe fillet, both at distance `r`.
    fn centre_y(&self, x: f64, r: f64, empty: bool) -> f64 {
        let side = if empty == self.empty_above { r } else { -r };
        self.c - self.k * x + side * self.f
    }

    /// The foot of the perpendicular from the fillet centre onto the face (the tangent point).
    fn tangent(&self, centre: Point2, r: f64, empty: bool) -> Point2 {
        let toward = if empty == self.empty_above { -r } else { r };
        Point2::new(
            centre.x + toward * self.k / self.f,
            centre.y + toward / self.f,
        )
    }
}

/// A fillet arc of at least `min_steps` chords from `begin` to `end` about `centre`, vertices
/// on the arc, the short way round, the end point exact. The per-chord rotation comes from
/// repeated exact half angles of the whole arc (square roots only), so the outline stays free
/// of platform trigonometry and bit-stable across platforms; the chord count is a power of two
/// and never below the requested bound, so the sagitta stays within the quarter-arc budget the
/// caller asked for.
fn fillet_arc(
    centre: Point2,
    radius: f64,
    begin: Point2,
    end: Point2,
    min_steps: usize,
) -> Vec<Point2> {
    let unit = |p: &Point2| {
        let (dx, dy) = (p.x - centre.x, p.y - centre.y);
        Point2::new(dx / radius, dy / radius)
    };
    let from = unit(&begin);
    let to = unit(&end);
    // Cosine and sine of the whole (minor) arc: the dot and the absolute cross product of the
    // unit directions.
    let dot = (from.x * to.x + from.y * to.y).min(1.0);
    let cross = from.x * to.y - from.y * to.x;
    let (mut c, mut s) = (dot, cross.abs());
    let mut chords = 1usize;
    while chords < min_steps.max(1) {
        // Half-angle formulas: both halves come from the same previous cosine.
        let next_c = ((1.0 + c) / 2.0).sqrt();
        s = ((1.0 - c) / 2.0).sqrt();
        c = next_c;
        chords *= 2;
    }
    let s = if cross < 0.0 { -s } else { s };
    let mut points = Vec::with_capacity(chords.saturating_add(1));
    let mut u = from;
    for _ in 0..chords {
        points.push(Point2::new(
            centre.x + radius * u.x,
            centre.y + radius * u.y,
        ));
        u = Point2::new(u.x * c - u.y * s, u.x * s + u.y * c);
    }
    points.push(end);
    points
}

/// The outer contour of an admitted tapered-flange section (GB/T 706 I-beam or channel shape,
/// GOST 8239 / 8240, EN 10365 UPN), centred on the middle of its `b` by `h` bounding box:
/// vertical end faces, inner faces of slope `k` rising toward the web, `t` the flange
/// thickness at the middle of the leg (GB/T 706 "middle leg thickness"), `r` the root fillets
/// and `r1` the toe fillets, every outer corner sharp. A toe radius past the end-face fit
/// ([`ToeArc`]'s spanning form, the published IS 808:2021 deep light beams and column rows)
/// spans the whole flange tip: its arc runs from the outer-face tip corner to its face
/// tangent. A zero radius leaves the sharp corner; each arc takes `forced_segments / 4` chords
/// when given, else a quarter of the [`detailed_arcs`] count of the larger radius.
fn tapered_outline(
    section: &ParametricSection,
    forced_segments: Option<u64>,
) -> Result<Vec<Point2>, SectionFailure> {
    let (family, &[h, b, s, t, r, r1, k]) = (section.family(), section.values()) else {
        return Err(contour_failure());
    };
    // The I has a web of width s centred in the flange (legs of (b - s) / 2 per side and two
    // web faces); the channel has its web on the -X side (one web face at s, one leg b - s).
    let (xw0, xw1, leg, i_shape) = match family {
        SectionFamily::TaperedI => ((b - s) / 2.0, (b + s) / 2.0, (b - s) / 2.0, true),
        _ => (0.0, s, b - s, false),
    };
    // The taper changes the thickness by k * leg / 2 from the middle of the leg to its ends.
    let taper = k * leg / 2.0;
    let (root, toe) = (t + taper, t - taper);
    let f = (1.0 + k * k).sqrt();
    // The four inner faces, each through its toe and root corners: the bottom-right face
    // y = toe + k (b - x) falls toward the right end, the top-right face rises as its mirror;
    // the left faces (an I only) mirror them in x.
    let face_br = Face {
        c: toe + k * b,
        k,
        f,
        empty_above: true,
    };
    let face_tr = Face {
        c: h - toe - k * b,
        k: -k,
        f,
        empty_above: false,
    };
    let face_tl = Face {
        c: h - toe,
        k,
        f,
        empty_above: false,
    };
    let face_bl = Face {
        c: toe,
        k: -k,
        f,
        empty_above: true,
    };
    let steps = match (r > 0.0 || r1 > 0.0, forced_segments) {
        (false, _) => 0,
        (true, Some(n)) => usize::try_from(n / 4).map_err(|_| contour_failure())?,
        (true, None) => {
            usize::try_from(segments_for(r.max(r1))? / 4).map_err(|_| contour_failure())?
        }
    };
    // The toe arc's centre for one flange tip. On the end-face form it sits `r1` in from the
    // tip on the face's material offset and the arc begins on the end face; on the spanning
    // form ([`ToeArc`]) it sits at the solved distance and the arc begins at the outer-face
    // tip corner, whose straight end face vanishes.
    let toe_centre = |face: &Face, right: bool| -> (Point2, bool) {
        let toe_arc = ToeArc::solve(r1, toe, k);
        let centre_x = if right {
            b - toe_arc.centre_offset_mm
        } else {
            toe_arc.centre_offset_mm
        };
        let centre = Point2::new(centre_x, face.centre_y(centre_x, r1, false));
        (centre, toe_arc.spans)
    };
    let mut points = Vec::new();
    points.push(Point2::new(0.0, 0.0));
    points.push(Point2::new(b, 0.0));
    // Bottom flange, right end: the toe fillet (end face into the inclined face), then the
    // root fillet (inclined face into the web face).
    if r1 > 0.0 {
        let (centre, spans) = toe_centre(&face_br, true);
        let mut arc = fillet_arc(
            centre,
            r1,
            if spans {
                Point2::new(b, 0.0)
            } else {
                Point2::new(b, centre.y)
            },
            face_br.tangent(centre, r1, false),
            steps,
        );
        // The spanning arc begins at the tip corner already pushed as the previous vertex; the
        // arc rebuilds its begin point, so drop the repeated vertex.
        if spans {
            arc.remove(0);
        }
        points.extend(arc);
    } else {
        points.push(Point2::new(b, toe));
    }
    if r > 0.0 {
        let centre = Point2::new(xw1 + r, face_br.centre_y(xw1 + r, r, true));
        points.extend(fillet_arc(
            centre,
            r,
            face_br.tangent(centre, r, true),
            Point2::new(xw1, centre.y),
            steps,
        ));
    } else {
        points.push(Point2::new(xw1, root));
    }
    // Top flange, right side: the root fillet (web face into the inclined face), then the toe
    // fillet (inclined face into the end face).
    if r > 0.0 {
        let centre = Point2::new(xw1 + r, face_tr.centre_y(xw1 + r, r, true));
        points.extend(fillet_arc(
            centre,
            r,
            Point2::new(xw1, centre.y),
            face_tr.tangent(centre, r, true),
            steps,
        ));
    } else {
        points.push(Point2::new(xw1, h - root));
    }
    if r1 > 0.0 {
        let (centre, spans) = toe_centre(&face_tr, true);
        points.extend(fillet_arc(
            centre,
            r1,
            face_tr.tangent(centre, r1, false),
            if spans {
                Point2::new(b, h)
            } else {
                Point2::new(b, centre.y)
            },
            steps,
        ));
        // On the spanning form the arc already ends at the tip corner, which the next
        // statement pushes; the exact repeat dedups.
    } else {
        points.push(Point2::new(b, h - toe));
    }
    points.push(Point2::new(b, h));
    points.push(Point2::new(0.0, h));
    if i_shape {
        // Top flange, left end: the toe fillet, then the root fillet (the traversal runs back
        // down the web face), mirrored in x about the section centre.
        if r1 > 0.0 {
            let (centre, spans) = toe_centre(&face_tl, false);
            let mut arc = fillet_arc(
                centre,
                r1,
                if spans {
                    Point2::new(0.0, h)
                } else {
                    Point2::new(0.0, centre.y)
                },
                face_tl.tangent(centre, r1, false),
                steps,
            );
            // The spanning arc begins at the pushed top-left tip corner; drop the repeat.
            if spans {
                arc.remove(0);
            }
            points.extend(arc);
        } else {
            points.push(Point2::new(0.0, h - toe));
        }
        if r > 0.0 {
            let centre = Point2::new(xw0 - r, face_tl.centre_y(xw0 - r, r, true));
            points.extend(fillet_arc(
                centre,
                r,
                face_tl.tangent(centre, r, true),
                Point2::new(xw0, centre.y),
                steps,
            ));
        } else {
            points.push(Point2::new(xw0, h - root));
        }
        // Bottom flange, left side: the root fillet (web face into the inclined face), then the
        // toe fillet (inclined face into the end face).
        if r > 0.0 {
            let centre = Point2::new(xw0 - r, face_bl.centre_y(xw0 - r, r, true));
            points.extend(fillet_arc(
                centre,
                r,
                Point2::new(xw0, centre.y),
                face_bl.tangent(centre, r, true),
                steps,
            ));
        } else {
            points.push(Point2::new(xw0, root));
        }
        if r1 > 0.0 {
            let (centre, spans) = toe_centre(&face_bl, false);
            points.extend(fillet_arc(
                centre,
                r1,
                face_bl.tangent(centre, r1, false),
                if spans {
                    Point2::new(0.0, 0.0)
                } else {
                    Point2::new(0.0, centre.y)
                },
                steps,
            ));
        } else {
            points.push(Point2::new(0.0, toe));
        }
    }
    // A spanning bottom-left toe ends at the contour's first vertex (0, 0); the closing edge
    // is implicit, so the repeated vertex goes.
    if points.len() > 2 && points.last() == points.first() {
        points.pop();
    }
    // Centre the outline on the middle of its bounding box, like every family.
    for p in &mut points {
        p.x -= b / 2.0;
        p.y -= h / 2.0;
    }
    points.dedup();
    Ok(points)
}

///
/// The shape is admitted again here (the kernel never trusts a caller's admission), so a refused
/// value is [`SectionFailure::Shape`] with its F04 code. A custom outline keeps its authored point
/// order and shape, translated as a whole so that the centre of its outer contour's bounding box
/// is the origin, like every family (the stored definition is unchanged); G05 decides its winding
/// and simplicity when it is extruded.
pub fn outline(
    shape: &SectionShape,
    representation: Representation,
) -> Result<SectionOutline, SectionFailure> {
    shape
        .validate()
        .map_err(|e| SectionFailure::Shape(e.code))?;
    match shape {
        SectionShape::Custom(custom) => Ok(custom_outline(custom)),
        SectionShape::Parametric(section) => parametric_outline(section, representation),
    }
}

/// The chord-sagitta bound the detailed outline's faceted arcs keep, in
/// millimetres (`0.0` when the outline is exactly polygonal). The mesh
/// approximation bound of a section member's wall faces comes from here.
pub fn detailed_sagitta_bound(shape: &SectionShape) -> Result<f64, SectionFailure> {
    Ok(outline(shape, Representation::Detailed)?.sagitta_bound_mm)
}

fn custom_outline(custom: &CustomSection) -> SectionOutline {
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for [x, y] in &custom.outer {
        lo = [lo[0].min(*x), lo[1].min(*y)];
        hi = [hi[0].max(*x), hi[1].max(*y)];
    }
    let centre = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let points = |contour: &[[f64; 2]]| {
        contour
            .iter()
            .map(|[x, y]| Point2::new(*x - centre[0], *y - centre[1]))
            .collect::<Vec<_>>()
    };
    SectionOutline {
        outer: points(&custom.outer),
        cavities: custom
            .cavities
            .iter()
            .map(|c| Cavity::polygon(points(c)))
            .collect(),
        width_mm: hi[0] - lo[0],
        height_mm: hi[1] - lo[1],
        approximated: false,
        sagitta_bound_mm: 0.0,
    }
}

fn parametric_outline(
    section: &ParametricSection,
    representation: Representation,
) -> Result<SectionOutline, SectionFailure> {
    parametric_outline_with(section, representation, None)
}

/// The outline with an optional fixed number of edges per full turn (a multiple of four), which
/// the tests use to compare the polygon with the exact area at an arbitrarily fine subdivision.
fn parametric_outline_with(
    section: &ParametricSection,
    representation: Representation,
    forced_segments: Option<u64>,
) -> Result<SectionOutline, SectionFailure> {
    let simplified = representation == Representation::Simplified;
    if let (SectionFamily::Chs, &[d, t]) = (section.family(), section.values()) {
        let n = if simplified {
            SIMPLIFIED_CIRCLE_SEGMENTS
        } else {
            match forced_segments {
                Some(n) => n,
                None => segments_for(d / 2.0)?,
            }
        };
        return Ok(SectionOutline {
            outer: circle(d / 2.0, n),
            cavities: vec![Cavity::polygon(reversed(circle(d / 2.0 - t, n)))],
            width_mm: d,
            height_mm: d,
            approximated: true,
            sagitta_bound_mm: detailed_arcs(d / 2.0).max_sagitta_mm,
        });
    }
    let used = if simplified {
        section.without_radius()
    } else {
        section.clone()
    };
    if let (SectionFamily::TaperedI | SectionFamily::TaperedC, &[h, b, .., r, r1, _]) =
        (used.family(), used.values())
    {
        let outer = tapered_outline(&used, forced_segments)?;
        return Ok(SectionOutline {
            outer,
            cavities: Vec::new(),
            width_mm: b,
            height_mm: h,
            approximated: r > 0.0 || r1 > 0.0 || simplified,
            sagitta_bound_mm: detailed_arcs(r.max(r1)).max_sagitta_mm,
        });
    }
    let radius = used.values().last().copied().unwrap_or(0.0);
    let (mut list, width, height) = corners(&used)?;
    shift(&mut list, width, height);
    // The outer bend of a cold-formed section is the largest radius; one edge count per section
    // keeps every arc on the same angular grid.
    let largest = list.iter().fold(0.0f64, |m, c| m.max(c.r));
    let n = if largest > 0.0 {
        match forced_segments {
            Some(n) => n,
            None => segments_for(largest)?,
        }
    } else {
        4
    };
    let outer = trace(&list, n)?;
    let mut cavities = Vec::new();
    if let (SectionFamily::Rhs, &[h, b, t, r]) = (used.family(), used.values()) {
        let inner_r = if r > t { r - t } else { 0.0 };
        let mut inner = vec![
            c(t, t, inner_r),
            c(b - t, t, inner_r),
            c(b - t, h - t, inner_r),
            c(t, h - t, inner_r),
        ];
        shift(&mut inner, width, height);
        cavities.push(Cavity::polygon(reversed(trace(&inner, n)?)));
    }
    Ok(SectionOutline {
        outer,
        cavities,
        width_mm: width,
        height_mm: height,
        approximated: radius > 0.0 || simplified,
        sagitta_bound_mm: detailed_arcs(largest).max_sagitta_mm,
    })
}

/// Raw input of a straight member of any section, element-local millimetres and radians.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionMember {
    /// Axis start `p1`.
    pub start: Point3,
    /// Axis end `p2`.
    pub end: Point3,
    /// The section shape.
    pub shape: SectionShape,
    /// Which outline to extrude.
    pub representation: Representation,
    /// Explicit roll about `+Z_m`; absent is zero.
    pub roll_rad: Option<f64>,
    /// Position of the section about the axis (P14). The default keeps the centred body.
    pub placement: SectionPlacement,
}

/// A sealed straight member of any section.
#[derive(Debug, Clone)]
pub struct SectionResult {
    body: Body,
    blob: Vec<u8>,
    digest: ContentDigest,
    net_area_mm2: f64,
    axis_length_mm: f64,
    volume_mm3: f64,
    approximated: bool,
}

impl SectionResult {
    /// The certified body (vertices, triangles, face table and normals).
    pub const fn body(&self) -> &Body {
        &self.body
    }

    /// The exact BCMESH01 blob of the placed mesh.
    pub fn blob(&self) -> &[u8] {
        &self.blob
    }

    /// SHA-256 of the blob.
    pub const fn mesh_digest(&self) -> ContentDigest {
        self.digest
    }

    /// Net area of the extruded outline, mm2 (shoelace of the generated polygon). This is the
    /// area of the detailed polygon the mesh is built from, not the exact section area: it
    /// differs from [`crate::model::section::SectionShape::exact_area_mm2`] by the arc
    /// approximation and is not used for quantities.
    pub const fn net_area_mm2(&self) -> f64 {
        self.net_area_mm2
    }

    /// The axis length the outline is extruded over, mm.
    pub const fn axis_length_mm(&self) -> f64 {
        self.axis_length_mm
    }

    /// Volume of the mesh `net_area * axis_length`, mm3 (the polygon, not the exact section).
    pub const fn volume_mm3(&self) -> f64 {
        self.volume_mm3
    }

    /// Whether the outline approximates (or, simplified, drops) a curve.
    pub const fn approximated(&self) -> bool {
        self.approximated
    }

    /// The member's F06 local-size policy.
    pub const fn tolerance(&self) -> Tolerance {
        self.body.tolerance()
    }
}

/// Builds a closed straight member of any admitted section, validating every submitted value.
///
/// Order: the section shape, then the P14 offsets themselves (finite, within the cap), then the
/// member frame from the axis, the outline's bounding box and the roll (the
/// [`crate::kernel::straight_member`] rules and codes), then the P14 solid length (the axis length moved
/// by the end offsets, positive), then the G05 outline admission and extrusion over that length,
/// then the rigid placement `world = R*local + q1` — with `q1` the shifted start point, or `p1`
/// itself for the default placement, which keeps the centred body bit for bit — and the G06
/// certification of one closed shell.
pub fn section_member(input: &SectionMember) -> Result<SectionResult, SectionFailure> {
    let shape = outline(&input.shape, input.representation)?;
    check_placement(&input.placement)
        .map_err(|(code, field, stage)| SectionFailure::Frame(Failure::one(code, field, stage)))?;
    let frame_input = StraightMember {
        start: input.start,
        end: input.end,
        width_mm: shape.width_mm,
        height_mm: shape.height_mm,
        roll_rad: input.roll_rad,
        placement: input.placement,
    };
    let frame = MemberFrame::new(
        input.start,
        input.end,
        shape.width_mm,
        shape.height_mm,
        input.roll_rad,
    )
    .map_err(|error| {
        let (code, field, stage) = locate(&frame_input, error);
        SectionFailure::Frame(Failure::one(code, field, stage))
    })?;
    let shifted = !input.placement.is_default();
    let length = if shifted {
        solid_length(frame.scale().axis_length_mm(), &input.placement).map_err(
            |(code, field, stage)| SectionFailure::Frame(Failure::one(code, field, stage)),
        )?
    } else {
        frame.scale().axis_length_mm()
    };
    let extrusion =
        extrude(&shape.outer, &shape.cavities, length).map_err(SectionFailure::Profile)?;
    let numeric = || {
        SectionFailure::Frame(Failure::one(
            beamcraft_kernel::diagnostic::Code::NumericUncertain,
            Field::Mesh,
            beamcraft_kernel::diagnostic::Stage::Build,
        ))
    };
    let origin = if shifted {
        let basis = frame.frame();
        let (x, y, z) = (basis.x(), basis.y(), basis.z());
        let shift_x =
            input.placement.plane.half_shift_mm(shape.width_mm) + input.placement.plane_offset_mm;
        let shift_y =
            input.placement.depth.half_shift_mm(shape.height_mm) + input.placement.depth_offset_mm;
        let mut moved = input.start;
        for (axis, mm) in [
            (z, input.placement.start_offset_mm),
            (x, shift_x),
            (y, shift_y),
        ] {
            let step = axis.scaled(mm).map_err(|_| numeric())?;
            moved = moved.translated(step).map_err(|_| numeric())?;
        }
        moved
    } else {
        input.start
    };
    let placement =
        RigidTransform::from_body_frame(frame.frame(), origin).map_err(|_| numeric())?;
    let local = TriMesh::from_blob(extrusion.mesh().blob())
        .map_err(|e| SectionFailure::Body(OpFailure::from_mesh(e, OpField::Body)))?;
    let placed = local
        .placed(&placement)
        .map_err(|e| SectionFailure::Body(OpFailure::from_mesh(e, OpField::Body)))?;
    let normals = extrusion
        .mesh()
        .face_normals()
        .iter()
        .map(|n| match n {
            Some(v) => placement
                .apply_vector(*v)
                .map(|w| Some([w.x(), w.y(), w.z()]))
                .map_err(|_| numeric()),
            None => Ok(None),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let body = Body::from_mesh(
        placed,
        extrusion
            .mesh()
            .face_table()
            .iter()
            .map(|id| id.replacen("extrusion:", "profile:", 1))
            .collect(),
        normals,
        Some(frame.scale().tolerance()),
    )
    .map_err(SectionFailure::Body)?;
    let blob = body.to_blob();
    let digest = Sha256::digest(&blob).map_err(|_| numeric())?;
    let net_area_mm2 = extrusion.net_area_mm2();
    let volume_mm3 = net_area_mm2 * length;
    if !volume_mm3.is_finite() || volume_mm3 <= 0.0 {
        return Err(SectionFailure::Profile(ProfileFailure::global(
            ProfileCode::NumericUncertain,
            beamcraft_kernel::profile::diagnostic::ProfileField::Thickness,
            beamcraft_kernel::diagnostic::Stage::Quantities,
        )));
    }
    Ok(SectionResult {
        body,
        blob,
        digest,
        net_area_mm2,
        axis_length_mm: length,
        volume_mm3,
        approximated: shape.approximated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::command::SectionDepthPosition;

    fn family(f: SectionFamily, values: &[f64]) -> ParametricSection {
        ParametricSection::new(f, values.to_vec()).unwrap()
    }

    fn signed(points: &[Point2]) -> f64 {
        let doubled: f64 = points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .map(|(p, q)| p.x * q.y - q.x * p.y)
            .sum();
        doubled / 2.0
    }

    fn polygon_area(o: &SectionOutline) -> f64 {
        o.cavities
            .iter()
            .fold(signed(&o.outer), |a, c| a + signed(c.points()))
    }

    fn samples() -> Vec<ParametricSection> {
        vec![
            family(SectionFamily::IShape, &[298.0, 149.0, 5.5, 8.0, 13.0]),
            family(SectionFamily::Channel, &[200.0, 80.0, 6.0, 10.0, 10.0]),
            family(
                SectionFamily::TaperedI,
                &[100.0, 68.0, 4.5, 7.6, 6.5, 3.3, 1.0 / 6.0],
            ),
            family(
                SectionFamily::TaperedC,
                &[50.0, 37.0, 4.5, 7.0, 7.0, 3.5, 0.1],
            ),
            family(SectionFamily::Angle, &[100.0, 75.0, 8.0, 10.0]),
            family(SectionFamily::Rhs, &[150.0, 100.0, 5.0, 10.0]),
            family(SectionFamily::Rhs, &[150.0, 100.0, 8.0, 6.0]),
            family(SectionFamily::Chs, &[114.0, 5.0]),
            family(SectionFamily::LippedC, &[150.0, 50.0, 15.0, 2.0, 3.0]),
            family(SectionFamily::PlainC, &[100.0, 40.0, 2.0, 3.0]),
            family(SectionFamily::LippedZ, &[200.0, 60.0, 18.0, 2.0, 3.0]),
            family(SectionFamily::Omega, &[40.0, 30.0, 20.0, 0.8, 1.0]),
        ]
    }

    #[test]
    fn a_finely_subdivided_polygon_converges_to_the_exact_area_of_every_family() {
        for section in samples() {
            let exact = section.exact_area_mm2();
            let at = |n: u64| {
                let o =
                    parametric_outline_with(&section, Representation::Detailed, Some(n)).unwrap();
                polygon_area(&o)
            };
            let (coarse, fine) = (at(256), at(16_384));
            assert!(
                (fine - exact).abs() <= 1e-7 * exact,
                "{:?}: polygon {fine} exact {exact}",
                section.family()
            );
            // The error shrinks with the square of the edge length (256 -> 16384 is 64 times).
            if (coarse - exact).abs() > 1e-9 * exact {
                assert!((coarse - exact).abs() > 100.0 * (fine - exact).abs());
            }
        }
    }

    #[test]
    fn a_sharp_outline_polygon_is_exactly_the_closed_form() {
        for section in samples() {
            let sharp = section.without_radius();
            let o = parametric_outline_with(&sharp, Representation::Detailed, None);
            if section.family() == SectionFamily::Chs {
                continue;
            }
            let area = polygon_area(&o.unwrap());
            let exact = sharp.exact_area_mm2();
            assert!(
                (area - exact).abs() <= 1e-12 * exact,
                "{:?}",
                section.family()
            );
        }
    }

    #[test]
    fn the_stored_detailed_polygon_overstates_a_root_fillet_and_the_exact_area_does_not() {
        // 30B1-like I section: the chord polygon of the four root fillets is larger than the arcs.
        let i = family(SectionFamily::IShape, &[298.0, 149.0, 5.5, 8.0, 13.0]);
        let polygon = polygon_area(&parametric_outline(&i, Representation::Detailed).unwrap());
        let exact = i.exact_area_mm2();
        assert!(polygon > exact);
        assert!((polygon - exact) / exact < 0.0035);
        let closed_form = 3935.0 + (4.0 - core::f64::consts::PI) * 169.0;
        assert!((exact - closed_form).abs() <= 1e-9 * closed_form);
    }

    fn input() -> SectionMember {
        SectionMember {
            start: Point3::ORIGIN,
            end: Point3::new(0.0, 0.0, 1000.0),
            shape: SectionShape::Parametric(family(SectionFamily::Rhs, &[150.0, 100.0, 5.0, 10.0])),
            representation: Representation::Detailed,
            roll_rad: None,
            placement: SectionPlacement::default(),
        }
    }

    #[test]
    fn a_shifted_section_moves_the_whole_outline_and_keeps_the_volume() {
        // Default: the bounding box straddles the axis over the full 1000 mm.
        let base = section_member(&input()).unwrap();
        assert_eq!(base.volume_mm3(), base.net_area_mm2() * 1000.0);
        let centre = base
            .body()
            .mesh()
            .vertices()
            .iter()
            .map(|p| p[1])
            .fold((f64::MAX, f64::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
        assert!((centre.0 + 75.0).abs() < 1e-9, "{centre:?}");
        assert!((centre.1 - 75.0).abs() < 1e-9, "{centre:?}");
        // Back: the box occupies Y_m in 0..h; start offset 250 shortens the solid to 750 mm.
        let mut shifted = input();
        shifted.placement = SectionPlacement {
            depth: SectionDepthPosition::Back,
            start_offset_mm: 250.0,
            ..SectionPlacement::default()
        };
        let moved = section_member(&shifted).unwrap();
        let bounds = moved
            .body()
            .mesh()
            .vertices()
            .iter()
            .map(|p| p[1])
            .fold((f64::MAX, f64::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
        assert!(bounds.0.abs() < 1e-9, "{bounds:?}");
        assert!((bounds.1 - 150.0).abs() < 1e-9, "{bounds:?}");
        let z = moved
            .body()
            .mesh()
            .vertices()
            .iter()
            .map(|p| p[2])
            .fold((f64::MAX, f64::MIN), |(lo, hi), z| (lo.min(z), hi.max(z)));
        assert!((z.0 - 250.0).abs() < 1e-9, "{z:?}");
        assert!((z.1 - 1000.0).abs() < 1e-9, "{z:?}");
        assert_eq!(moved.volume_mm3(), base.net_area_mm2() * 750.0);
    }
}
