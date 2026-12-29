// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! V04 `Pick` (F06 section 9) and snap queries over a pinned view snapshot.
//!
//! Both are read-only, bounded and answered at exactly the snapshot's revision. Every hit names
//! an element and, when its body has FeatureIds (the canonical boxes of plates, beams and
//! columns), a FeatureId, and carries world positions computed by the engine; no hit contains a
//! triangle, vertex or buffer index. A ray pick also hits bodies without FeatureIds (an I-section
//! member, a plate with a through hole) by their mesh: the nearest front-facing triangle names
//! its element only, with `feature_id` `None`. A read-only reference is never picked (R01): it is
//! reported as skipped even though it carries a display mesh. A body a query cannot consider at
//! all (the point form, no face target) is listed in [`PickResult::skipped`] rather than
//! approximated.
//!
//! Pick follows F06 exactly: closed face rectangles enlarged by `eps_pick` with the parallel
//! test `|u . n| < 1e-6`; edge and vertex distances to the closed finite segment
//! `{o + t*u : 0 <= t <= t_max}` with `t` clamped at its ends; the point form measures to the
//! closed features; acceptance at `radius_mm + eps_pick`; ordering by the quantized parameter or
//! distance, then ElementId, kind rank, local id and `t`; at most `max_hits` hits with a
//! `truncated` flag. Not implemented: the cancellation token and request deadline polls (the
//! engine's query API has no cancellation yet); the scan is bounded by the element and feature
//! caps instead.
//!
//! Snap (V04) finds, around a point, box vertices (`vertex`), the start and end of a member's
//! axis (`axis_end`) and the nearest point of a member's axis segment (`axis`). The axis of a
//! member box runs between the centres of its `f.z0` and `f.z1` faces, which are the authored
//! axis points plus the translation (F06 section 6).
//!
//! Every query carries a [`SelectionFilter`] (V11), the state of the UI's selection switches:
//! a class that is off takes its elements out of the scan without a refusal and without a
//! `skipped` entry. The switches are view state: they change picking, never the model or the
//! snapshot token.

use crate::element::{ElementId, ElementKind};
use crate::error::{ViewCode, ViewError};
use crate::query::feature::NamedFeatures;
use crate::query::feature::{
    BodyKind, BoxFeatures, FeatureId, FeatureKind, V3, add, cross, dot, finite, norm, scale, sub,
};
use crate::query::snapshot::{ElementEntry, SnapshotToken, ViewSnapshot, rotate_vector};
use core::cmp::Ordering;

/// The pick band of F06 section 9: one micrometre.
pub const EPS_PICK_MM: f64 = 0.001;
/// Largest absolute origin or point coordinate.
pub const MAX_COORDINATE_MM: f64 = 4_000_000_000.0;
/// Largest absolute direction component.
pub const MAX_DIRECTION_COMPONENT: f64 = 1_000_000_000.0;
/// Shortest direction before normalization.
pub const MIN_DIRECTION_NORM: f64 = 1e-6;
/// Default and largest ray length.
pub const MAX_T_MM: f64 = 4_000_000_000.0;
/// Largest query radius.
pub const MAX_RADIUS_MM: f64 = 1_000_000.0;
/// Default hit count.
pub const DEFAULT_MAX_HITS: u32 = 16;
/// Largest hit count.
pub const MAX_HITS: u32 = 64;
/// Most elements one query scans.
pub const MAX_SCANNED_ELEMENTS: usize = 65_536;
/// A face is parallel to the ray, and not hit, when `|u . n|` is below this.
const PARALLEL: f64 = 1e-6;
/// Work bound of the kept candidates before they are sorted and cut back to `max_hits`.
const KEEP: usize = 1024;

/// One selection switch of the bottom bar (V11): the class of objects a pick may select.
///
/// The switches are view state: they change picking, never the model or the snapshot token.
/// Bolts, welds, holes and items have no registered snapshot kinds yet; their switches are
/// accepted and take nothing out of a query until those kinds arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SelectionClass {
    /// Steel parts: plates, beams, columns and the reserved part kinds.
    Parts,
    /// Assemblies and their connections.
    Assemblies,
    /// Bolts (no snapshot kind yet).
    Bolts,
    /// Welds (no snapshot kind yet).
    Welds,
    /// Holes (element attributes today; no snapshot kind yet).
    Holes,
    /// Plan grids.
    Grids,
    /// Construction objects: helper points, lines, circles and planes (T02).
    ConstructionObjects,
    /// Items (elements with foreign or own mesh geometry; deferred after the MVP).
    Items,
}

impl SelectionClass {
    /// Every switch, in bottom-bar order.
    pub const ALL: [Self; 8] = [
        Self::Parts,
        Self::Assemblies,
        Self::Bolts,
        Self::Welds,
        Self::Holes,
        Self::Grids,
        Self::ConstructionObjects,
        Self::Items,
    ];

    /// The wire token of the switch.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Parts => "parts",
            Self::Assemblies => "assemblies",
            Self::Bolts => "bolts",
            Self::Welds => "welds",
            Self::Holes => "holes",
            Self::Grids => "grids",
            Self::ConstructionObjects => "construction_objects",
            Self::Items => "items",
        }
    }

    /// Parses an exact wire token.
    pub fn parse(token: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|c| c.as_str() == token)
    }

    const fn bit(self) -> u8 {
        1 << (self as u8)
    }

    /// Whether an element of `kind` belongs to this switch.
    const fn covers(self, kind: ElementKind) -> bool {
        match self {
            Self::Parts => kind.is_part(),
            Self::Assemblies => matches!(kind, ElementKind::Assembly | ElementKind::Connection),
            Self::Grids => matches!(kind, ElementKind::Grid),
            Self::ConstructionObjects => matches!(kind, ElementKind::Construction),
            Self::Bolts | Self::Welds | Self::Holes | Self::Items => false,
        }
    }
}

/// The selection switches one pick honours: which classes of objects it may return.
///
/// The default is every switch on, which is also what a query built before V11 means: the
/// switches narrow a query, they never widen it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SelectionFilter {
    off: u8,
}

impl SelectionFilter {
    /// Every switch on: the pick may return any object.
    pub const ALL: Self = Self { off: 0 };

    /// The filter with `class` set to `on`.
    pub const fn with(self, class: SelectionClass, on: bool) -> Self {
        Self {
            off: if on {
                self.off & !class.bit()
            } else {
                self.off | class.bit()
            },
        }
    }

    /// Whether the `class` switch is on.
    pub const fn allows_class(self, class: SelectionClass) -> bool {
        self.off & class.bit() == 0
    }

    /// The off switches, in bottom-bar order.
    pub fn off_classes(self) -> Vec<SelectionClass> {
        SelectionClass::ALL
            .into_iter()
            .filter(|c| !self.allows_class(*c))
            .collect()
    }

    /// Whether an element of `kind` may be picked. A read-only reference is never pickable
    /// whatever the switches say (R01); that rule stays ahead of this one.
    pub fn allows(self, kind: ElementKind) -> bool {
        SelectionClass::ALL
            .iter()
            .any(|c| self.allows_class(*c) && c.covers(kind))
    }

    /// The filter with every class of the comma-separated `text` turned off; an empty text
    /// excludes nothing. The text is at most 256 bytes and an unknown or empty token is
    /// [`ViewCode::ArgumentInvalid`].
    pub fn parse_excluded(text: &str) -> Result<Self, ViewError> {
        let invalid = || ViewError::new(ViewCode::ArgumentInvalid);
        if text.len() > 256 {
            return Err(invalid());
        }
        let mut filter = Self::ALL;
        if text.is_empty() {
            return Ok(filter);
        }
        for token in text.split(',') {
            filter = filter.with(SelectionClass::parse(token).ok_or_else(invalid)?, false);
        }
        Ok(filter)
    }
}

/// The ray form of a pick.
#[derive(Debug, Clone, PartialEq)]
pub struct RayPick {
    /// Ray origin in world millimetres.
    pub origin_mm: [f64; 3],
    /// Ray direction; normalized by the engine.
    pub direction: [f64; 3],
    /// Largest ray parameter.
    pub t_max_mm: f64,
    /// Feature kinds to hit: nonempty, no repeats.
    pub targets: Vec<FeatureKind>,
    /// Edge and vertex acceptance radius.
    pub radius_mm: f64,
    /// Most hits returned.
    pub max_hits: u32,
    /// Whether back-facing faces are hit.
    pub include_backfaces: bool,
    /// The selection switches the query honours; the default is every switch on.
    pub selection: SelectionFilter,
    /// Whether foreign display bodies (reference-kind elements of a received file) take part.
    /// The engineering pick keeps them out (R01: foreign content is never engineering
    /// picking); only a viewer's own display pick of a read-only file turns this on.
    pub include_reference: bool,
}

impl RayPick {
    /// A ray pick with the F06 defaults (`t_max` 4e9 mm, radius 0, 16 hits, front faces only).
    pub fn new(origin_mm: [f64; 3], direction: [f64; 3], targets: Vec<FeatureKind>) -> Self {
        Self {
            origin_mm,
            direction,
            t_max_mm: MAX_T_MM,
            targets,
            radius_mm: 0.0,
            max_hits: DEFAULT_MAX_HITS,
            include_backfaces: false,
            selection: SelectionFilter::ALL,
            include_reference: false,
        }
    }
}

/// The point form of a pick.
#[derive(Debug, Clone, PartialEq)]
pub struct PointPick {
    /// Query point in world millimetres.
    pub point_mm: [f64; 3],
    /// Acceptance radius.
    pub radius_mm: f64,
    /// Feature kinds to find: nonempty, no repeats.
    pub targets: Vec<FeatureKind>,
    /// Most hits returned.
    pub max_hits: u32,
    /// The selection switches the query honours; the default is every switch on.
    pub selection: SelectionFilter,
}

impl PointPick {
    /// A point pick with the F06 defaults (radius 0, 16 hits).
    pub fn new(point_mm: [f64; 3], targets: Vec<FeatureKind>) -> Self {
        Self {
            point_mm,
            radius_mm: 0.0,
            targets,
            max_hits: DEFAULT_MAX_HITS,
            selection: SelectionFilter::ALL,
        }
    }
}

/// One pick request.
#[derive(Debug, Clone, PartialEq)]
pub enum PickQuery {
    /// Ray form.
    Ray(RayPick),
    /// Point form.
    Point(PointPick),
}

impl PickQuery {
    /// The selection switches of either form.
    pub const fn selection(&self) -> SelectionFilter {
        match self {
            Self::Ray(ray) => ray.selection,
            Self::Point(point) => point.selection,
        }
    }

    /// Whether foreign display bodies take part (a ray flag; a point query never scans them).
    pub const fn include_reference(&self) -> bool {
        match self {
            Self::Ray(ray) => ray.include_reference,
            Self::Point(_) => false,
        }
    }
}

/// One pick hit (F06 hit record).
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    /// The owning element.
    pub element_id: ElementId,
    /// The feature, when the body has FeatureIds; `None` for an element-level mesh hit.
    pub feature_id: Option<FeatureId>,
    /// Its kind.
    pub feature_kind: FeatureKind,
    /// Ray parameter (ray form only).
    pub t_mm: Option<f64>,
    /// Distance to the feature; 0 for a ray hit on a face.
    pub distance_mm: f64,
    /// The hit point (ray on a face) or the closest point of the feature.
    pub point_world_mm: [f64; 3],
    /// Outward unit normal of a face, `None` otherwise.
    pub normal_world: Option<[f64; 3]>,
    /// Whether the face faces away from the ray (or the point lies behind it).
    pub back_facing: bool,
    /// Whether a face hit lies on the exact rectangle's boundary or in its enlargement.
    pub boundary: bool,
}

/// The answer of [`pick`].
#[derive(Debug, Clone, PartialEq)]
pub struct PickResult {
    /// The snapshot the answer belongs to.
    pub token: SnapshotToken,
    /// Hits in F06 order, at most `max_hits`.
    pub hits: Vec<Hit>,
    /// True when more hits qualified than were returned.
    pub truncated: bool,
    /// Elements a query could not consider: the point form, no face target against a body
    /// without FeatureIds, or a read-only reference, in id order.
    pub skipped: Vec<ElementId>,
}

fn non_finite() -> ViewError {
    ViewError::new(ViewCode::NonFinite)
}
/// Shared with the steel crate.
pub fn input() -> ViewError {
    ViewError::new(ViewCode::PickInputInvalid)
}
/// Shared with the steel crate.
pub fn limit() -> ViewError {
    ViewError::new(ViewCode::PickLimit)
}
fn uncertain() -> ViewError {
    ViewError::new(ViewCode::NumericUncertain)
}

fn check_point(p: [f64; 3]) -> Result<(), ViewError> {
    if p.iter().any(|v| v.abs() > MAX_COORDINATE_MM) {
        return Err(input());
    }
    Ok(())
}

fn check_common<T: PartialEq>(radius: f64, max_hits: u32, targets: &[T]) -> Result<(), ViewError> {
    if max_hits > MAX_HITS || radius > MAX_RADIUS_MM {
        return Err(limit());
    }
    if max_hits == 0 || radius < 0.0 || targets.is_empty() {
        return Err(input());
    }
    for (i, a) in targets.iter().enumerate() {
        if targets.iter().skip(i + 1).any(|b| b == a) {
            return Err(input());
        }
    }
    Ok(())
}

/// The normalized direction of a validated ray.
fn validate_ray(ray: &RayPick) -> Result<V3, ViewError> {
    let numbers = ray
        .origin_mm
        .iter()
        .chain(&ray.direction)
        .chain([&ray.t_max_mm, &ray.radius_mm]);
    if numbers.into_iter().any(|v| !v.is_finite()) {
        return Err(non_finite());
    }
    check_common(ray.radius_mm, ray.max_hits, &ray.targets)?;
    check_point(ray.origin_mm)?;
    if ray.t_max_mm < 0.0
        || ray.t_max_mm > MAX_T_MM
        || ray
            .direction
            .iter()
            .any(|v| v.abs() > MAX_DIRECTION_COMPONENT)
    {
        return Err(input());
    }
    let length = norm(ray.direction);
    if !length.is_finite() {
        return Err(uncertain());
    }
    if length < MIN_DIRECTION_NORM {
        return Err(input());
    }
    Ok(scale(ray.direction, 1.0 / length))
}

fn validate_point(point: &PointPick) -> Result<(), ViewError> {
    if point
        .point_mm
        .iter()
        .chain([&point.radius_mm])
        .any(|v| !v.is_finite())
    {
        return Err(non_finite());
    }
    check_common(point.radius_mm, point.max_hits, &point.targets)?;
    check_point(point.point_mm)
}

/// The closest point of the closed segment `[a, b]` to `p`, and its parameter in `[0, 1]`.
fn closest_on_segment(p: V3, a: V3, b: V3) -> (V3, f64) {
    let d = sub(b, a);
    let len2 = dot(d, d);
    let s = if len2 > 0.0 {
        (dot(sub(p, a), d) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (add(a, scale(d, s)), s)
}

/// The closest pair between the ray segment `o + s*d1`, `s` in `[0, 1]`, and the edge
/// `p + t*d2`, `t` in `[0, 1]`: the smallest `s` among minimizing pairs, the edge point and the
/// distance.
///
/// The minimum lies at a segment end, at the projection of an edge end, or at the interior
/// solution of the two-line problem. Every candidate's distance is measured from its parameter
/// and the smallest wins, so a nearly parallel pair keeps an interior crossing (the interior
/// solution is computed from the components perpendicular to the edge, which stays accurate as
/// the lines approach parallel) and an imprecise parameter can only lose to a true minimum.
fn segment_segment(o: V3, d1: V3, p: V3, q: V3) -> (f64, V3, f64) {
    let d2 = sub(q, p);
    let r = sub(o, p);
    let (a, e) = (dot(d1, d1), dot(d2, d2));
    let at = |s: f64| add(o, scale(d1, s));
    let measure = |s: f64| {
        let (point, _) = closest_on_segment(at(s), p, q);
        (s, point, norm(sub(at(s), point)))
    };
    if a <= 0.0 {
        return measure(0.0);
    }
    let project = |x: V3| (dot(sub(x, o), d1) / a).clamp(0.0, 1.0);
    let mut candidates = vec![0.0, 1.0, project(p), project(q)];
    if e > 0.0 {
        // The interior minimizer of the two lines, from the parts perpendicular to the edge:
        // subtracting projections as vectors avoids the cancellation of `a*e - b*b` when the
        // lines are nearly parallel.
        let along = scale(d2, 1.0 / e.sqrt());
        let w = sub(d1, scale(along, dot(d1, along)));
        let r_perp = sub(r, scale(along, dot(r, along)));
        let ww = dot(w, w);
        if ww > 0.0 {
            let s = (-dot(r_perp, w) / ww).clamp(0.0, 1.0);
            if s.is_finite() {
                candidates.push(s);
            }
        }
    }
    let mut best = measure(0.0);
    for s in candidates {
        let candidate = measure(s);
        let tie = (candidate.2 - best.2).abs() <= 1e-12 * (1.0 + best.2);
        if candidate.2 < best.2 && !tie || tie && candidate.0 < best.0 {
            best = candidate;
        }
    }
    best
}

fn wanted(targets: &[FeatureKind], kind: FeatureKind) -> bool {
    targets.contains(&kind)
}

fn hits_of(features: &BoxFeatures, query: &PickQuery, dir: V3) -> Result<Vec<Hit>, ViewError> {
    let mut out = Vec::new();
    let element_id = features.element;
    let band = |radius: f64| radius + EPS_PICK_MM;
    let id = |kind, role| features.id(kind, role).ok_or_else(uncertain);
    match query {
        PickQuery::Ray(ray) => {
            let o = ray.origin_mm;
            if wanted(&ray.targets, FeatureKind::Face) {
                for (role, face) in features.faces.iter().enumerate() {
                    let n = face.normal;
                    let un = dot(dir, n);
                    if un.abs() < PARALLEL {
                        continue;
                    }
                    let back = un > 0.0;
                    if back && !ray.include_backfaces {
                        continue;
                    }
                    let [a, b, _, d] = face.corners;
                    let t = canonical(dot(sub(a, o), n) / un);
                    if !t.is_finite() {
                        return Err(uncertain());
                    }
                    if !(0.0..=ray.t_max_mm).contains(&t) {
                        continue;
                    }
                    let hit = add(o, scale(dir, t));
                    let (eu, ev) = (sub(b, a), sub(d, a));
                    let (lu, lv) = (norm(eu), norm(ev));
                    let rel = sub(hit, a);
                    let (s, r) = (dot(rel, eu) / lu, dot(rel, ev) / lv);
                    if !(s.is_finite() && r.is_finite() && finite(hit)) {
                        return Err(uncertain());
                    }
                    let enlarged = |x: f64, l: f64| (-EPS_PICK_MM..=l + EPS_PICK_MM).contains(&x);
                    if !(enlarged(s, lu) && enlarged(r, lv)) {
                        continue;
                    }
                    out.push(Hit {
                        element_id,
                        feature_id: Some(id(FeatureKind::Face, role)?),
                        feature_kind: FeatureKind::Face,
                        t_mm: Some(t),
                        distance_mm: 0.0,
                        point_world_mm: hit,
                        normal_world: Some(n),
                        back_facing: back,
                        boundary: !(s > 0.0 && s < lu && r > 0.0 && r < lv),
                    });
                }
            }
            let d1 = scale(dir, ray.t_max_mm);
            if wanted(&ray.targets, FeatureKind::Edge) {
                for role in 0..12 {
                    let [p, q] = features.edge(role).ok_or_else(uncertain)?;
                    let (s, point, distance) = segment_segment(o, d1, p, q);
                    let t = canonical(s * ray.t_max_mm);
                    if !(distance.is_finite() && t.is_finite() && finite(point)) {
                        return Err(uncertain());
                    }
                    if distance <= band(ray.radius_mm) {
                        out.push(Hit {
                            element_id,
                            feature_id: Some(id(FeatureKind::Edge, role)?),
                            feature_kind: FeatureKind::Edge,
                            t_mm: Some(t),
                            distance_mm: distance,
                            point_world_mm: point,
                            normal_world: None,
                            back_facing: false,
                            boundary: false,
                        });
                    }
                }
            }
            if wanted(&ray.targets, FeatureKind::Vertex) {
                for (role, v) in features.vertices.iter().enumerate() {
                    let t = canonical(dot(sub(*v, o), dir).clamp(0.0, ray.t_max_mm));
                    let distance = norm(sub(add(o, scale(dir, t)), *v));
                    if !(distance.is_finite() && t.is_finite()) {
                        return Err(uncertain());
                    }
                    if distance <= band(ray.radius_mm) {
                        out.push(Hit {
                            element_id,
                            feature_id: Some(id(FeatureKind::Vertex, role)?),
                            feature_kind: FeatureKind::Vertex,
                            t_mm: Some(t),
                            distance_mm: distance,
                            point_world_mm: *v,
                            normal_world: None,
                            back_facing: false,
                            boundary: false,
                        });
                    }
                }
            }
        }
        PickQuery::Point(point) => {
            let p = point.point_mm;
            if wanted(&point.targets, FeatureKind::Face) {
                for (role, face) in features.faces.iter().enumerate() {
                    let [a, b, _, d] = face.corners;
                    let (eu, ev) = (sub(b, a), sub(d, a));
                    let (lu, lv) = (norm(eu), norm(ev));
                    let rel = sub(p, a);
                    let (s, r) = (dot(rel, eu) / lu, dot(rel, ev) / lv);
                    let (cs, cr) = (s.clamp(0.0, lu), r.clamp(0.0, lv));
                    let q = add(a, add(scale(eu, cs / lu), scale(ev, cr / lv)));
                    let distance = norm(sub(p, q));
                    if !(distance.is_finite() && finite(q)) {
                        return Err(uncertain());
                    }
                    if distance <= band(point.radius_mm) {
                        out.push(Hit {
                            element_id,
                            feature_id: Some(id(FeatureKind::Face, role)?),
                            feature_kind: FeatureKind::Face,
                            t_mm: None,
                            distance_mm: distance,
                            point_world_mm: q,
                            normal_world: Some(face.normal),
                            back_facing: dot(sub(p, q), face.normal) < 0.0,
                            boundary: !(s > 0.0 && s < lu && r > 0.0 && r < lv),
                        });
                    }
                }
            }
            if wanted(&point.targets, FeatureKind::Edge) {
                for role in 0..12 {
                    let [a, b] = features.edge(role).ok_or_else(uncertain)?;
                    let (q, _) = closest_on_segment(p, a, b);
                    let distance = norm(sub(p, q));
                    if !distance.is_finite() {
                        return Err(uncertain());
                    }
                    if distance <= band(point.radius_mm) {
                        out.push(Hit {
                            element_id,
                            feature_id: Some(id(FeatureKind::Edge, role)?),
                            feature_kind: FeatureKind::Edge,
                            t_mm: None,
                            distance_mm: distance,
                            point_world_mm: q,
                            normal_world: None,
                            back_facing: false,
                            boundary: false,
                        });
                    }
                }
            }
            if wanted(&point.targets, FeatureKind::Vertex) {
                for (role, v) in features.vertices.iter().enumerate() {
                    let distance = norm(sub(p, *v));
                    if !distance.is_finite() {
                        return Err(uncertain());
                    }
                    if distance <= band(point.radius_mm) {
                        out.push(Hit {
                            element_id,
                            feature_id: Some(id(FeatureKind::Vertex, role)?),
                            feature_kind: FeatureKind::Vertex,
                            t_mm: None,
                            distance_mm: distance,
                            point_world_mm: *v,
                            normal_world: None,
                            back_facing: false,
                            boundary: false,
                        });
                    }
                }
            }
        }
    }
    Ok(out)
}

fn nearest_triangle(p: V3, [a, b, c]: [V3; 3]) -> V3 {
    let (u, v, r) = (sub(b, a), sub(c, a), sub(p, a));
    let (uu, uv, vv) = (dot(u, u), dot(u, v), dot(v, v));
    let det = uu * vv - uv * uv;
    if det > 0.0 {
        let s = (vv * dot(r, u) - uv * dot(r, v)) / det;
        let t = (uu * dot(r, v) - uv * dot(r, u)) / det;
        if s >= 0.0 && t >= 0.0 && s + t <= 1.0 {
            return add(a, add(scale(u, s), scale(v, t)));
        }
    }
    let mut best = a;
    let mut distance = norm(sub(p, a));
    for (start, end) in [(a, b), (b, c), (c, a)] {
        let (q, _) = closest_on_segment(p, start, end);
        let d = norm(sub(p, q));
        if d < distance {
            distance = d;
            best = q;
        }
    }
    best
}

fn named_hits(
    features: &NamedFeatures,
    query: &PickQuery,
    dir: V3,
    max: usize,
) -> Result<(Vec<Hit>, bool), ViewError> {
    let mut hits = Vec::new();
    let mut truncated = false;
    let (targets, radius) = match query {
        PickQuery::Ray(q) => (&q.targets, q.radius_mm),
        PickQuery::Point(q) => (&q.targets, q.radius_mm),
    };
    if wanted(targets, FeatureKind::Face) {
        for face in &features.faces {
            let mut best: Option<Hit> = None;
            for triangle in &face.triangles {
                let [a, b, c] = *triangle;
                let n = cross(sub(b, a), sub(c, a));
                let length = norm(n);
                if !(length > 0.0 && length.is_finite()) {
                    continue;
                }
                let n = scale(n, 1.0 / length);
                let (point, t, distance, back) = match query {
                    PickQuery::Ray(q) => {
                        let un = dot(dir, n);
                        if un.abs() < PARALLEL || (un > 0.0 && !q.include_backfaces) {
                            continue;
                        }
                        let t = canonical(dot(sub(a, q.origin_mm), n) / un);
                        if !(0.0..=q.t_max_mm).contains(&t) {
                            continue;
                        }
                        let p = add(q.origin_mm, scale(dir, t));
                        if norm(sub(p, nearest_triangle(p, *triangle))) > EPS_PICK_MM {
                            continue;
                        }
                        (p, Some(t), 0.0, un > 0.0)
                    }
                    PickQuery::Point(q) => {
                        let point = nearest_triangle(q.point_mm, *triangle);
                        let distance = norm(sub(q.point_mm, point));
                        if distance > radius + EPS_PICK_MM {
                            continue;
                        }
                        (point, None, distance, dot(sub(q.point_mm, point), n) < 0.0)
                    }
                };
                if !finite(point) || !distance.is_finite() {
                    return Err(uncertain());
                }
                let hit = Hit {
                    element_id: features.element,
                    feature_id: Some(face.id.clone()),
                    feature_kind: FeatureKind::Face,
                    t_mm: t,
                    distance_mm: distance,
                    point_world_mm: point,
                    normal_world: Some(n),
                    back_facing: back,
                    boundary: false,
                };
                if best.as_ref().is_none_or(|old| order(&hit, old).is_lt()) {
                    best = Some(hit);
                }
            }
            if let Some(mut hit) = best {
                hit.boundary = face.boundary.iter().any(|[a, b]| {
                    norm(sub(
                        hit.point_world_mm,
                        closest_on_segment(hit.point_world_mm, *a, *b).0,
                    )) <= EPS_PICK_MM
                });
                hits.push(hit);
            }
            if hits.len() > KEEP {
                truncated |= keep_best(&mut hits, max, order);
            }
        }
    }
    let candidates = features
        .edges
        .iter()
        .filter(|_| wanted(targets, FeatureKind::Edge))
        .map(|e| (&e.id, e.ends, FeatureKind::Edge))
        .chain(
            features
                .vertices
                .iter()
                .filter(|_| wanted(targets, FeatureKind::Vertex))
                .map(|(id, v)| (id, [*v, *v], FeatureKind::Vertex)),
        );
    for (id, [a, b], kind) in candidates {
        let (point, t, distance) = match query {
            PickQuery::Ray(q) if kind == FeatureKind::Edge => {
                let (s, point, distance) =
                    segment_segment(q.origin_mm, scale(dir, q.t_max_mm), a, b);
                (point, Some(canonical(s * q.t_max_mm)), distance)
            }
            PickQuery::Ray(q) => {
                let t = canonical(dot(sub(a, q.origin_mm), dir).clamp(0.0, q.t_max_mm));
                (a, Some(t), norm(sub(a, add(q.origin_mm, scale(dir, t)))))
            }
            PickQuery::Point(q) => {
                let point = if kind == FeatureKind::Vertex {
                    a
                } else {
                    closest_on_segment(q.point_mm, a, b).0
                };
                (point, None, norm(sub(point, q.point_mm)))
            }
        };
        if !finite(point) || !distance.is_finite() {
            return Err(uncertain());
        }
        if distance <= radius + EPS_PICK_MM {
            hits.push(Hit {
                element_id: features.element,
                feature_id: Some(id.clone()),
                feature_kind: kind,
                t_mm: t,
                distance_mm: distance,
                point_world_mm: point,
                normal_world: None,
                back_facing: false,
                boundary: false,
            });
        }
        if hits.len() > KEEP {
            truncated |= keep_best(&mut hits, max, order);
        }
    }
    Ok((hits, truncated))
}

fn word(bytes: &[u8], at: usize) -> Option<f64> {
    Some(f64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

fn triangle_index(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Whether the closed ray segment `o + t*u`, `0 <= t <= t_max`, meets the axis-aligned box.
fn ray_meets_box(o: V3, u: V3, t_max: f64, min: V3, max: V3) -> bool {
    let (mut lo, mut hi) = (0.0_f64, t_max);
    for (((d, at), near), far) in u.iter().zip(o.iter()).zip(min.iter()).zip(max.iter()) {
        if d.abs() < PARALLEL {
            if at < near || at > far {
                return false;
            }
        } else {
            let (mut a, mut b) = ((near - at) / d, (far - at) / d);
            if a > b {
                core::mem::swap(&mut a, &mut b);
            }
            lo = lo.max(a);
            hi = hi.min(b);
            if lo > hi {
                return false;
            }
        }
    }
    true
}

/// The nearest front-facing triangle of a body without box features, along the ray: an
/// element-level hit with no FeatureId (F06 section 5 rule 9 forbids inventing box roles for
/// such a body). The face band and rectangle enlargement of the box form have no mesh
/// counterpart: the hit lies on the exact triangle, `boundary` is always false, and back faces
/// follow `include_backfaces`. Several triangles may share the smallest parameter; the first
/// scanned wins, which no result can observe (one hit per element, the same surface).
fn mesh_hit(
    snapshot: &ViewSnapshot,
    entry: &ElementEntry,
    ray: &RayPick,
    dir: V3,
) -> Result<Option<Hit>, ViewError> {
    let Some(mesh) = snapshot.mesh_at(entry.full.mesh_slot) else {
        return Err(uncertain());
    };
    if !ray_meets_box(
        ray.origin_mm,
        dir,
        ray.t_max_mm,
        entry.full.world_bounds.min,
        entry.full.world_bounds.max,
    ) {
        return Ok(None);
    }
    let bytes = mesh.bytes();
    // The blob was validated on admission, so every read below is in range; a short read is
    // reported, never panicked on.
    let vertices = usize::try_from(mesh.vertex_count()).map_err(|_| uncertain())?;
    let count = usize::try_from(mesh.triangle_count()).map_err(|_| uncertain())?;
    let indices = 32 + vertices * 24;
    let vertex = |i: u32| -> Option<V3> {
        let at = 32 + usize::try_from(i).ok()? * 24;
        Some([
            word(bytes, at)?,
            word(bytes, at + 8)?,
            word(bytes, at + 16)?,
        ])
    };
    let o = ray.origin_mm;
    let mut best: Option<(f64, V3, V3, bool)> = None;
    for triangle in 0..count {
        let at = indices + triangle * 12;
        let (Some(a), Some(b), Some(c)) = (
            triangle_index(bytes, at).and_then(vertex),
            triangle_index(bytes, at + 4).and_then(vertex),
            triangle_index(bytes, at + 8).and_then(vertex),
        ) else {
            return Err(uncertain());
        };
        // World positions: the blob is element-local, then rigid placement is applied.
        let world = |p| add(rotate_vector(p, entry.orientation_xyzw), entry.placement_mm);
        let (a, b, c) = (world(a), world(b), world(c));
        let (e1, e2) = (sub(b, a), sub(c, a));
        let n = cross(e1, e2);
        let length = norm(n);
        if !(length > 0.0 && length.is_finite()) {
            continue;
        }
        let n = scale(n, 1.0 / length);
        let un = dot(dir, n);
        if un.abs() < PARALLEL {
            continue;
        }
        let back = un > 0.0;
        if back && !ray.include_backfaces {
            continue;
        }
        let t = canonical(dot(sub(a, o), n) / un);
        if !t.is_finite() {
            return Err(uncertain());
        }
        if !(0.0..=ray.t_max_mm).contains(&t) {
            continue;
        }
        let point = add(o, scale(dir, t));
        let rel = sub(point, a);
        let (d11, d12, d22) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
        let det = d11 * d22 - d12 * d12;
        if det <= 0.0 {
            continue;
        }
        let (su, sv) = (
            (d22 * dot(rel, e1) - d12 * dot(rel, e2)) / det,
            (d11 * dot(rel, e2) - d12 * dot(rel, e1)) / det,
        );
        if !(su.is_finite() && sv.is_finite() && finite(point)) {
            return Err(uncertain());
        }
        // The closed triangle: an edge or corner hit belongs to both neighbours and names the
        // same element either way.
        if su < 0.0 || sv < 0.0 || su + sv > 1.0 {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(smallest, _, _, _)| t < *smallest)
        {
            best = Some((t, point, n, back));
        }
    }
    Ok(best.map(|(t, point, normal, back)| Hit {
        element_id: entry.id,
        feature_id: None,
        feature_kind: FeatureKind::Face,
        t_mm: Some(t),
        distance_mm: 0.0,
        point_world_mm: point,
        normal_world: Some(normal),
        back_facing: back,
        boundary: false,
    }))
}

/// `x` with negative zero replaced by positive zero: `total_cmp` orders `-0.0` before `0.0`,
/// which would let a sign decide a tie that F06 breaks by identity.
fn canonical(x: f64) -> f64 {
    x + 0.0
}

/// The F06 quantum of a parameter or distance.
fn quantum(x: f64) -> f64 {
    canonical((canonical(x) / EPS_PICK_MM).floor())
}

fn order(a: &Hit, b: &Hit) -> Ordering {
    let key = |h: &Hit| quantum(h.t_mm.unwrap_or(h.distance_mm));
    let local = |h: &Hit| h.feature_id.as_ref().map(FeatureId::local_id);
    key(a)
        .total_cmp(&key(b))
        .then_with(|| a.element_id.to_string().cmp(&b.element_id.to_string()))
        .then_with(|| a.feature_kind.rank().cmp(&b.feature_kind.rank()))
        .then_with(|| local(a).cmp(&local(b)))
        .then_with(|| {
            canonical(a.t_mm.unwrap_or(a.distance_mm))
                .total_cmp(&canonical(b.t_mm.unwrap_or(b.distance_mm)))
        })
}

/// Keeps the best `max` of `items` under `cmp`, and whether more than `max` qualified.
fn keep_best<T>(items: &mut Vec<T>, max: usize, cmp: impl Fn(&T, &T) -> Ordering) -> bool {
    items.sort_by(&cmp);
    let truncated = items.len() > max;
    items.truncate(max);
    truncated
}

/// `Pick`: the ordered hits of a ray or point query against the snapshot.
///
/// Errors carry no partial hits: a non-finite number is `GEO_NON_FINITE`; `max_hits` above 64,
/// a radius above 1,000,000 mm or more than 65,536 elements is `GEO_PICK_LIMIT`; a zero hit
/// count, a negative radius or `t_max`, a `t_max` above 4e9 mm, an out-of-range origin, point or
/// direction component, a too-short direction or empty or repeated targets is
/// `GEO_PICK_INPUT_INVALID`; a non-finite intermediate is `GEO_NUMERIC_UNCERTAIN`.
pub fn pick(snapshot: &ViewSnapshot, query: &PickQuery) -> Result<PickResult, ViewError> {
    let (dir, max_hits) = match query {
        PickQuery::Ray(ray) => (validate_ray(ray)?, ray.max_hits),
        PickQuery::Point(point) => {
            validate_point(point)?;
            ([0.0; 3], point.max_hits)
        }
    };
    if snapshot.len() > MAX_SCANNED_ELEMENTS {
        return Err(limit());
    }
    let max = usize::try_from(max_hits).map_err(|_| limit())?;
    let mut hits = Vec::new();
    let mut truncated = false;
    let mut skipped = Vec::new();
    for entry in snapshot.elements() {
        // Foreign display geometry is never engineering picking (R01): a read-only reference
        // stays in `skipped` even though it carries a display mesh. A viewer's own display
        // pick of a received file asks for them explicitly (`include_reference`), and the
        // same mesh scan ([`mesh_hit`]) names the body.
        let foreign = entry.kind == ElementKind::Reference;
        if foreign && !query.include_reference() {
            skipped.push(entry.id);
            continue;
        }
        // A switch that is off takes the element out of the query: no hit, no refusal and no
        // `skipped` entry, because the query understood the element and chose not to select it.
        // A foreign body has no selection class at all: with `include_reference` it scans
        // whatever the switches say, because its display pick is the only way it is selected.
        if !foreign && !query.selection().allows(entry.kind) {
            continue;
        }
        match BoxFeatures::world(snapshot, entry) {
            Some(features) => hits.extend(hits_of(&features, query, dir)?),
            None => {
                if let Some(features) = NamedFeatures::world(snapshot, entry) {
                    let (extra, cut) = named_hits(&features, query, dir, max)?;
                    hits.extend(extra);
                    truncated |= cut;
                } else {
                    match query {
                        PickQuery::Ray(ray) if wanted(&ray.targets, FeatureKind::Face) => {
                            if let Some(hit) = mesh_hit(snapshot, entry, ray, dir)? {
                                hits.push(hit);
                            }
                        }
                        _ => skipped.push(entry.id),
                    }
                }
            }
        }
        if hits.len() > KEEP {
            truncated |= keep_best(&mut hits, max, order);
        }
    }
    truncated |= keep_best(&mut hits, max, order);
    Ok(PickResult {
        token: snapshot.token().clone(),
        hits,
        truncated,
        skipped,
    })
}

/// What a snap candidate snaps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapKind {
    /// A box vertex.
    Vertex,
    /// The start or end point of a member's axis.
    AxisEnd,
    /// The nearest point of a member's axis segment.
    Axis,
    /// Intersection of a U and V grid segment.
    GridIntersection,
    /// Endpoint of a grid segment.
    GridEnd,
    /// Closest point of a grid segment.
    GridLine,
    /// Closest point on a named physical edge of a beam or plate.
    Edge,
    /// Halfway along a physical edge, member reference axis or grid segment.
    Midpoint,
    /// Halfway along a member's authored reference axis.
    Center,
    /// A construction object's helper point (T02).
    ConstructionPoint,
    /// An end of a construction object's helper line (T02).
    ConstructionEnd,
    /// The nearest point of a construction object's helper line (T02).
    ConstructionLine,
    /// The centre of a construction object's helper circle (T02).
    ConstructionCenter,
    /// The nearest point of a construction object's helper circle (T02).
    ConstructionCircle,
    /// The nearest point of a construction object's helper plane (T02).
    ConstructionPlane,
    /// The foot of the perpendicular from the last picked point ([`SnapContext::from`]) on a
    /// member reference axis, physical edge or grid segment.
    Perpendicular,
    /// A point on the common boundary of two model bodies.
    Intersection,
}

impl SnapKind {
    /// Every kind, in rank order: the order the snap panel lists them in.
    pub const ALL: [Self; 17] = [
        Self::Vertex,
        Self::AxisEnd,
        Self::Axis,
        Self::GridIntersection,
        Self::GridEnd,
        Self::GridLine,
        Self::Edge,
        Self::Midpoint,
        Self::Center,
        Self::ConstructionPoint,
        Self::ConstructionEnd,
        Self::ConstructionLine,
        Self::ConstructionCenter,
        Self::ConstructionCircle,
        Self::ConstructionPlane,
        Self::Perpendicular,
        Self::Intersection,
    ];

    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vertex => "vertex",
            Self::AxisEnd => "axis_end",
            Self::Axis => "axis",
            Self::GridIntersection => "grid_intersection",
            Self::GridEnd => "grid_end",
            Self::GridLine => "grid_line",
            Self::Edge => "edge",
            Self::Midpoint => "midpoint",
            Self::Center => "center",
            Self::ConstructionPoint => "construction_point",
            Self::ConstructionEnd => "construction_end",
            Self::ConstructionLine => "construction_line",
            Self::ConstructionCenter => "construction_center",
            Self::ConstructionCircle => "construction_circle",
            Self::ConstructionPlane => "construction_plane",
            Self::Perpendicular => "perpendicular",
            Self::Intersection => "intersection",
        }
    }

    /// Parses an exact wire token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "vertex" => Some(Self::Vertex),
            "axis_end" => Some(Self::AxisEnd),
            "axis" => Some(Self::Axis),
            "grid_intersection" => Some(Self::GridIntersection),
            "grid_end" => Some(Self::GridEnd),
            "grid_line" => Some(Self::GridLine),
            "edge" => Some(Self::Edge),
            "midpoint" => Some(Self::Midpoint),
            "center" => Some(Self::Center),
            "construction_point" => Some(Self::ConstructionPoint),
            "construction_end" => Some(Self::ConstructionEnd),
            "construction_line" => Some(Self::ConstructionLine),
            "construction_center" => Some(Self::ConstructionCenter),
            "construction_circle" => Some(Self::ConstructionCircle),
            "construction_plane" => Some(Self::ConstructionPlane),
            "perpendicular" => Some(Self::Perpendicular),
            "intersection" => Some(Self::Intersection),
            _ => None,
        }
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Vertex => 0,
            Self::AxisEnd => 1,
            Self::Axis => 2,
            Self::GridIntersection => 3,
            Self::GridEnd => 4,
            Self::GridLine => 5,
            Self::Edge => 6,
            Self::Midpoint => 7,
            Self::Center => 8,
            Self::ConstructionPoint => 9,
            Self::ConstructionEnd => 10,
            Self::ConstructionLine => 11,
            Self::ConstructionCenter => 12,
            Self::ConstructionCircle => 13,
            Self::ConstructionPlane => 14,
            Self::Perpendicular => 15,
            Self::Intersection => 16,
        }
    }

    /// Whether the kind names an arbitrary point of a continuous line or surface, so it is
    /// admitted only under the nearest switch.
    pub const fn is_continuous(self) -> bool {
        matches!(
            self,
            Self::Axis
                | Self::Edge
                | Self::GridLine
                | Self::ConstructionLine
                | Self::ConstructionCircle
                | Self::ConstructionPlane
        )
    }
}

/// One snap request.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapQuery {
    /// Query point in world millimetres.
    pub point_mm: [f64; 3],
    /// Acceptance radius.
    pub radius_mm: f64,
    /// What to snap to: nonempty, no repeats.
    pub kinds: Vec<SnapKind>,
    /// Most candidates returned.
    pub max_hits: u32,
}

/// Persistent grid snap address, independent of mesh features.
#[derive(Debug, Clone, PartialEq)]
pub struct GridSnapIdentity {
    /// First axis (U for intersections).
    pub axis_id: ElementId,
    /// Second, V axis for intersections.
    pub other_axis_id: Option<ElementId>,
    /// First axis label.
    pub label: String,
    /// Second axis label.
    pub other_label: Option<String>,
}

/// One snap candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapCandidate {
    /// Grid line identities and labels; absent for engineering-body candidates.
    pub grid: Option<GridSnapIdentity>,
    /// The owning element.
    pub element_id: ElementId,
    /// What it snaps to.
    pub kind: SnapKind,
    /// The vertex FeatureId of a `vertex` candidate.
    pub feature_id: Option<FeatureId>,
    /// For axis and helper-line candidates, the position along the line from its start (0) to
    /// its end (1); 0.5 names a midpoint.
    pub axis_parameter: Option<f64>,
    /// The snap point in world millimetres.
    pub point_world_mm: [f64; 3],
    /// Distance from the query point.
    pub distance_mm: f64,
}

/// The answer of [`snap`].
#[derive(Debug, Clone, PartialEq)]
pub struct SnapResult {
    /// The snapshot the answer belongs to.
    pub token: SnapshotToken,
    /// Candidates ordered by quantized distance, kind, ElementId, FeatureId and parameter.
    pub candidates: Vec<SnapCandidate>,
    /// True when more candidates qualified than were returned.
    pub truncated: bool,
    /// Elements whose bodies have no FeatureIds and were not scanned, in id order.
    pub skipped: Vec<ElementId>,
}

/// An authored member reference axis from the same verified inspection as the snapshot.
/// This is independent of the physical section's offsets, cuts and bounding box.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberSnapAxis {
    /// Owning beam or column.
    pub element_id: ElementId,
    /// Authored reference points, transformed to world millimetres.
    pub points_mm: Vec<[f64; 3]>,
}

/// Source gates are independent of point kinds. Grid guides belong to reference geometry;
/// construction objects are their own source family (T02).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapSources {
    /// Authored member reference axes and their discrete points.
    pub reference: bool,
    /// Physical body vertices, edges and their discrete points.
    pub geometry: bool,
    /// Grid guides, additionally requiring the reference gate.
    pub grids: bool,
    /// Construction objects (T02): helper points, lines, circles and planes.
    pub construction: bool,
}
impl Default for SnapSources {
    fn default() -> Self {
        Self {
            reference: true,
            geometry: true,
            grids: true,
            construction: true,
        }
    }
}

/// Where one snap candidate comes from: the source gate a candidate must pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SnapOrigin {
    /// Physical body features.
    Geometry,
    /// Authored member reference axes.
    Reference,
    /// Grid guides, gated by reference as well as grids.
    Grid,
    /// Construction objects (T02).
    Construction,
}

/// Joins the unnamed crease segments that continue each other in a straight line: a cap
/// edge is cut into pieces wherever the triangulation met it, but the user sees, and snaps to
/// the midpoint of, the whole edge. A named corner always ends a segment.
fn merge_collinear(
    mut edges: Vec<[V3; 2]>,
    corners: &std::collections::BTreeSet<[u64; 3]>,
) -> Vec<[V3; 2]> {
    let bits = |p: V3| p.map(|v| if v == 0.0 { 0 } else { v.to_bits() });
    let straight = |a: V3, m: V3, b: V3| {
        let (u, w) = (sub(m, a), sub(b, m));
        let cross = [
            u[1] * w[2] - u[2] * w[1],
            u[2] * w[0] - u[0] * w[2],
            u[0] * w[1] - u[1] * w[0],
        ];
        let along = u[0] * w[0] + u[1] * w[1] + u[2] * w[2];
        along > 0.0 && norm(cross) <= 1e-9 * norm(u) * norm(w)
    };
    // Bounded: each pass joins one pair or stops, and there are fewer passes than segments.
    for _ in 0..edges.len() {
        let mut at: std::collections::BTreeMap<[u64; 3], Vec<usize>> =
            std::collections::BTreeMap::new();
        for (i, [a, b]) in edges.iter().enumerate() {
            at.entry(bits(*a)).or_default().push(i);
            at.entry(bits(*b)).or_default().push(i);
        }
        let joint = at.iter().find_map(|(point, ids)| {
            let [i, j] = ids.as_slice() else {
                return None;
            };
            if corners.contains(point) {
                return None;
            }
            let (ei, ej) = (edges.get(*i)?, edges.get(*j)?);
            // Orient both through the shared point: `far_i -> m -> far_j`.
            let (far_i, m) = if bits(ei[1]) == *point {
                (ei[0], ei[1])
            } else {
                (ei[1], ei[0])
            };
            let far_j = if bits(ej[0]) == *point { ej[1] } else { ej[0] };
            straight(far_i, m, far_j).then_some((*i, *j, [far_i, far_j]))
        });
        let Some((i, j, joined)) = joint else {
            break;
        };
        let (low, high) = (i.min(j), i.max(j));
        edges.swap_remove(high);
        edges.swap_remove(low);
        edges.push(joined);
    }
    edges
}

/// Pinned construction-coordinate context. Source/type gates apply before truncation.
#[derive(Clone, Copy)]
pub struct SnapContext<'a> {
    /// Complete visible grid set; no magnetic relationship is created.
    pub grids: &'a [beamcraft_model::grid::Grid],
    /// Authored reference axes from the same model inspection.
    pub member_axes: &'a [MemberSnapAxis],
    /// Construction objects of the project (T02), in any order; each is admitted once.
    pub construction: &'a [beamcraft_model::construction::ConstructionObject],
    /// Restrict candidates to this working plane, preserving their exact coordinates.
    pub plane: Option<crate::work_plane::WorkPlane>,
    /// Where vertical grid guides are met when `plane` restricts nothing: a guide has no height
    /// of its own. Bodies and axes ignore it and snap at any depth.
    pub guide_plane: Option<crate::work_plane::WorkPlane>,
    /// In a face-on view, consider physical edges, member axes and their points (vertices,
    /// midpoints, axis ends) at any depth. The perpendicular is measured in this plane, but
    /// hits retain their world coordinates.
    pub line_projection: Option<crate::work_plane::WorkPlane>,
    /// Optional cursor ray: accept a cone around the pointer instead of a sphere around a point.
    pub cursor: Option<SnapCursor>,
    /// Which geometry families may supply candidates.
    pub sources: SnapSources,
    /// Permit arbitrary points on lines; does not enable endpoints, midpoints or intersections.
    pub nearest: bool,
    /// The last picked point in world millimetres: the start of [`SnapKind::Perpendicular`].
    /// Without it no perpendicular candidate is offered.
    pub from: Option<[f64; 3]>,
}
impl Default for SnapContext<'_> {
    fn default() -> Self {
        Self {
            grids: &[],
            member_axes: &[],
            construction: &[],
            plane: None,
            guide_plane: None,
            line_projection: None,
            cursor: None,
            sources: SnapSources::default(),
            nearest: true,
            from: None,
        }
    }
}
impl SnapContext<'_> {
    fn line_context(&self) -> Self {
        Self {
            plane: self.plane.filter(|_| self.line_projection.is_none()),
            ..*self
        }
    }

    fn allows(&self, kind: SnapKind, origin: SnapOrigin) -> bool {
        let source = match origin {
            SnapOrigin::Geometry => self.sources.geometry,
            SnapOrigin::Reference => self.sources.reference,
            SnapOrigin::Grid => self.sources.reference && self.sources.grids,
            SnapOrigin::Construction => self.sources.construction,
        };
        source && (self.nearest || !kind.is_continuous())
    }
}

/// Validated 3D cursor ray with a bounded perspective cone or constant orthographic radius.
#[derive(Debug, Clone, Copy)]
pub struct SnapCursor {
    origin: V3,
    direction: V3,
    aperture: f64,
    radius_mm: Option<f64>,
}
impl SnapCursor {
    /// Admit and normalize a ray. Aperture is positive and at most 0.1 radians in tangent form.
    pub fn new(origin_mm: V3, direction: V3, aperture: f64) -> Result<Self, ViewError> {
        if !aperture.is_finite() || !(0.0..=0.1).contains(&aperture) || aperture == 0.0 {
            return Err(input());
        }
        let ray = RayPick::new(origin_mm, direction, vec![FeatureKind::Vertex]);
        Ok(Self {
            origin: origin_mm,
            direction: validate_ray(&ray)?,
            aperture,
            radius_mm: None,
        })
    }

    /// Admit an orthographic cursor with a constant world-space aperture radius.
    pub fn orthographic(origin_mm: V3, direction: V3, radius_mm: f64) -> Result<Self, ViewError> {
        if !radius_mm.is_finite() || radius_mm <= 0.0 || radius_mm > MAX_RADIUS_MM {
            return Err(input());
        }
        let mut cursor = Self::new(origin_mm, direction, 0.01)?;
        cursor.radius_mm = Some(radius_mm);
        Ok(cursor)
    }
}

fn snap_distance(p: V3, point: V3, band: f64, context: &SnapContext<'_>) -> Option<f64> {
    let (distance, band) = if let Some(cursor) = context.cursor {
        let delta = sub(point, cursor.origin);
        let t = dot(delta, cursor.direction);
        if !(0.0..=MAX_T_MM).contains(&t) {
            return None;
        }
        (
            norm(sub(delta, scale(cursor.direction, t))),
            cursor.radius_mm.unwrap_or(cursor.aperture * t) + EPS_PICK_MM,
        )
    } else {
        (norm(sub(p, point)), band)
    };
    (distance <= band && on_plane(point, context.plane)).then_some(distance)
}

fn on_plane(point: V3, plane: Option<crate::work_plane::WorkPlane>) -> bool {
    plane.is_none_or(|p| p.to_local(point).is_ok_and(|[_, _, z]| z.abs() <= 1e-6))
}

/// The unit vector along `v`, or `None` when `v` is zero or the normalization is uncertain.
fn normalized(v: V3) -> Option<V3> {
    let length = norm(v);
    (length > 0.0 && length.is_finite()).then(|| scale(v, 1.0 / length))
}

/// A unit vector perpendicular to the unit vector `n`, picked by the smallest-component rule so
/// the choice is deterministic for every direction.
fn perpendicular(n: V3) -> Option<V3> {
    let helper = if n[0].abs() <= n[1].abs() && n[0].abs() <= n[2].abs() {
        [1.0, 0.0, 0.0]
    } else if n[1].abs() <= n[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    normalized(cross(n, helper))
}

fn closest_in_plane(p: V3, a: V3, b: V3, context: &SnapContext<'_>) -> Option<(V3, f64)> {
    if let Some(plane) = context.plane {
        let [_, _, az] = plane.to_local(a).ok()?;
        let [_, _, bz] = plane.to_local(b).ok()?;
        if az.abs() > 1e-6 || bz.abs() > 1e-6 {
            let denominator = az - bz;
            if denominator.abs() < 1e-12 {
                return None;
            }
            let t = az / denominator;
            return (0.0..=1.0)
                .contains(&t)
                .then(|| (add(a, scale(sub(b, a), t)), t));
        }
    }
    if let Some(cursor) = context.cursor {
        let (_, point, _) = segment_segment(cursor.origin, scale(cursor.direction, MAX_T_MM), a, b);
        return Some(closest_on_segment(point, a, b));
    }
    Some(closest_on_segment(p, a, b))
}

/// Finds the point nearest the cursor on a precomputed joint. A plane admits points lying on
/// it, including where the joint crosses it. Equal projected distances prefer the near joint.
pub fn snap_intersection(
    segments: &[crate::query::intersection::DisplaySegment],
    cursor: SnapCursor,
    plane: Option<crate::work_plane::WorkPlane>,
    visible: impl Fn(&crate::query::intersection::DisplaySegment, V3) -> bool,
) -> Option<V3> {
    let context = SnapContext {
        cursor: Some(cursor),
        plane,
        ..Default::default()
    };
    segments
        .iter()
        .filter_map(|segment| {
            let [a, b] = segment.points;
            let (point, _) = closest_in_plane(cursor.origin, a, b, &context)?;
            let distance = snap_distance(cursor.origin, point, 0.0, &context)?;
            if !visible(segment, point) {
                return None;
            }
            let depth = dot(sub(point, cursor.origin), cursor.direction);
            Some((point, quantum(distance), depth))
        })
        .min_by(|(_, a, za), (_, b, zb)| a.total_cmp(b).then_with(|| za.total_cmp(zb)))
        .map(|(point, _, _)| point.map(clean_snap_mm))
}

fn snap_order(a: &SnapCandidate, b: &SnapCandidate) -> Ordering {
    let local = |c: &SnapCandidate| c.feature_id.as_ref().map(FeatureId::local_id);
    quantum(a.distance_mm)
        .total_cmp(&quantum(b.distance_mm))
        .then_with(|| a.kind.rank().cmp(&b.kind.rank()))
        .then_with(|| a.element_id.to_string().cmp(&b.element_id.to_string()))
        .then_with(|| {
            a.grid
                .as_ref()
                .map(|g| (g.axis_id, g.other_axis_id))
                .cmp(&b.grid.as_ref().map(|g| (g.axis_id, g.other_axis_id)))
        })
        .then_with(|| local(a).cmp(&local(b)))
        .then_with(|| {
            canonical(a.axis_parameter.unwrap_or(0.0))
                .total_cmp(&canonical(b.axis_parameter.unwrap_or(0.0)))
        })
}

/// Snap: the candidates within `radius_mm + eps_pick` of a point.
///
/// Inputs follow the point form of [`pick`] (same codes and caps); `kinds` replaces `targets`.
pub fn snap(snapshot: &ViewSnapshot, query: &SnapQuery) -> Result<SnapResult, ViewError> {
    let mut result = snap_bodies(snapshot, query, &SnapContext::default())?;
    clean_snap_points(&mut result);
    Ok(result)
}

/// A snap coordinate within `EPS_PICK_MM` of a whole millimetre is rounding residue of the
/// pick ray (a hit computed as `origin + t·direction` on an axis-aligned plane keeps a
/// ±2⁻³⁹-scale error whose sign changes run to run, issue 611): clamp it to that value, so
/// a stored point lies exactly where the model says and a negative zero never forms.
/// Larger offsets pass unchanged.
fn clean_snap_mm(x: f64) -> f64 {
    let exact = x.round();
    // `+ 0.0` folds a negative zero into a positive one, like `canonical`.
    if (x - exact).abs() < EPS_PICK_MM {
        exact + 0.0
    } else {
        x + 0.0
    }
}

/// Cleans every candidate point of one result. Both snap entry points route their
/// candidates through here, so no caller — window tools, engine consumers, tests —
/// receives a coordinate that the pick ray rounded.
fn clean_snap_points(result: &mut SnapResult) {
    for candidate in &mut result.candidates {
        candidate.point_world_mm = candidate.point_world_mm.map(clean_snap_mm);
    }
}

fn snap_bodies(
    snapshot: &ViewSnapshot,
    query: &SnapQuery,
    context: &SnapContext<'_>,
) -> Result<SnapResult, ViewError> {
    if query
        .point_mm
        .iter()
        .chain([&query.radius_mm])
        .any(|v| !v.is_finite())
    {
        return Err(non_finite());
    }
    check_common(query.radius_mm, query.max_hits, &query.kinds)?;
    check_point(query.point_mm)?;
    if snapshot.len() > MAX_SCANNED_ELEMENTS {
        return Err(limit());
    }
    let max = usize::try_from(query.max_hits).map_err(|_| limit())?;
    if context.member_axes.len() > MAX_SCANNED_ELEMENTS {
        return Err(limit());
    }
    if context.construction.len() > beamcraft_model::construction::MAX_CONSTRUCTION_OBJECTS {
        return Err(limit());
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut point_budget = 1_048_576usize;
    for axis in context.member_axes {
        if !seen.insert(axis.element_id)
            || !(2..=beamcraft_model::limits::CONTOUR_POINT_CAP).contains(&axis.points_mm.len())
            || !snapshot
                .element(&axis.element_id)
                .is_some_and(|e| e.kind.is_linear_member())
        {
            return Err(input());
        }
        point_budget = point_budget
            .checked_sub(axis.points_mm.len())
            .ok_or_else(limit)?;
        for point in &axis.points_mm {
            check_point(*point)?;
        }
    }
    let mut helper_ids = std::collections::BTreeSet::new();
    for object in context.construction {
        if !helper_ids.insert(object.id) {
            return Err(input());
        }
        object.validate().map_err(|e| match e.code {
            beamcraft_model::error::ErrorCode::NonFiniteNumber => non_finite(),
            _ => input(),
        })?;
    }
    let p = query.point_mm;
    let band = query.radius_mm + EPS_PICK_MM;
    let line_context = context.line_context();
    let mut candidates = Vec::new();
    let mut truncated = false;
    let mut skipped = Vec::new();
    for entry in snapshot.elements() {
        // `geometry` marks a point of the body itself; an unnamed crease edge of a cut body
        // is geometry without a FeatureId.
        let mut push = |kind,
                        feature_id: Option<FeatureId>,
                        axis_parameter,
                        point: V3,
                        geometry: bool|
         -> Result<(), ViewError> {
            if !context.allows(
                kind,
                if geometry {
                    SnapOrigin::Geometry
                } else {
                    SnapOrigin::Reference
                },
            ) {
                return Ok(());
            }
            let distance = norm(sub(p, point));
            if !(distance.is_finite() && finite(point)) {
                return Err(uncertain());
            }
            // A face-on view offers the points of an edge at any depth, like the edge itself.
            if let Some(distance) = snap_distance(p, point, band, &line_context) {
                candidates.push(SnapCandidate {
                    grid: None,
                    element_id: entry.id,
                    kind,
                    feature_id,
                    axis_parameter,
                    point_world_mm: point,
                    distance_mm: distance,
                });
                if candidates.len() > KEEP {
                    truncated |= keep_best(&mut candidates, max, snap_order);
                }
            }
            Ok(())
        };
        if let Some(features) = NamedFeatures::world(snapshot, entry) {
            // The crease edges no FeatureId names (a cut cap's own edges, a wall edge running
            // from a cap corner to the far end) still bound the body the user sees, so they
            // snap as geometry without an id, and so do their unnamed ends.
            let key = |[a, b]: [V3; 2]| {
                let bits = |p: V3| p.map(|v| if v == 0.0 { 0 } else { v.to_bits() });
                let (a, b) = (bits(a), bits(b));
                if a <= b { [a, b] } else { [b, a] }
            };
            let named: std::collections::BTreeSet<_> =
                features.edges.iter().map(|edge| key(edge.ends)).collect();
            let mut corners: std::collections::BTreeSet<_> = features
                .vertices
                .iter()
                .map(|(_, p)| p.map(|v| if v == 0.0 { 0 } else { v.to_bits() }))
                .collect();
            let mut unnamed = std::collections::BTreeSet::new();
            let unnamed_edges: Vec<[V3; 2]> = features
                .faces
                .iter()
                .flat_map(|face| face.boundary.iter().copied())
                .filter(|ends| !named.contains(&key(*ends)) && unnamed.insert(key(*ends)))
                .collect();
            let unnamed_edges = merge_collinear(unnamed_edges, &corners);
            if query.kinds.contains(&SnapKind::Vertex) {
                for (id, point) in features.vertices {
                    push(SnapKind::Vertex, Some(id), None, point, true)?;
                }
                for point in unnamed_edges.iter().flatten() {
                    if corners.insert(point.map(|v| if v == 0.0 { 0 } else { v.to_bits() })) {
                        push(SnapKind::Vertex, None, None, *point, true)?;
                    }
                }
            }
            for [a, b] in unnamed_edges {
                if query.kinds.contains(&SnapKind::Perpendicular)
                    && let Some((point, s)) = context
                        .from
                        .and_then(|from| perpendicular_foot(from, a, b, context.line_projection))
                {
                    push(SnapKind::Perpendicular, None, Some(s), point, true)?;
                }
                if query.kinds.contains(&SnapKind::Midpoint) {
                    push(
                        SnapKind::Midpoint,
                        None,
                        Some(0.5),
                        scale(add(a, b), 0.5),
                        true,
                    )?;
                }
                if query.kinds.contains(&SnapKind::Edge)
                    && let Some((point, s)) = closest_in_plane(p, a, b, &line_context)
                {
                    push(SnapKind::Edge, None, Some(s), point, true)?;
                }
            }
            for edge in features.edges {
                let [a, b] = edge.ends;
                if query.kinds.contains(&SnapKind::Perpendicular)
                    && let Some((point, s)) = context
                        .from
                        .and_then(|from| perpendicular_foot(from, a, b, context.line_projection))
                {
                    push(
                        SnapKind::Perpendicular,
                        Some(edge.id.clone()),
                        Some(s),
                        point,
                        true,
                    )?;
                }
                if query.kinds.contains(&SnapKind::Midpoint) {
                    push(
                        SnapKind::Midpoint,
                        Some(edge.id.clone()),
                        Some(0.5),
                        scale(add(a, b), 0.5),
                        true,
                    )?;
                }
                if query.kinds.contains(&SnapKind::Edge)
                    && let Some((point, s)) = closest_in_plane(p, a, b, &line_context)
                {
                    push(SnapKind::Edge, Some(edge.id), Some(s), point, true)?;
                }
            }
            continue;
        }
        let Some(features) = BoxFeatures::world(snapshot, entry) else {
            skipped.push(entry.id);
            continue;
        };
        if query.kinds.contains(&SnapKind::Vertex) {
            for (role, v) in features.vertices.iter().enumerate() {
                let id = features
                    .id(FeatureKind::Vertex, role)
                    .ok_or_else(uncertain)?;
                push(SnapKind::Vertex, Some(id), None, *v, true)?;
            }
        }
        for role in 0..12 {
            let [a, b] = features.edge(role).ok_or_else(uncertain)?;
            let id = features.id(FeatureKind::Edge, role).ok_or_else(uncertain)?;
            if query.kinds.contains(&SnapKind::Perpendicular)
                && let Some((point, s)) = context
                    .from
                    .and_then(|from| perpendicular_foot(from, a, b, context.line_projection))
            {
                push(
                    SnapKind::Perpendicular,
                    Some(id.clone()),
                    Some(s),
                    point,
                    true,
                )?;
            }
            if query.kinds.contains(&SnapKind::Midpoint) {
                push(
                    SnapKind::Midpoint,
                    Some(id.clone()),
                    Some(0.5),
                    scale(add(a, b), 0.5),
                    true,
                )?;
            }
            if query.kinds.contains(&SnapKind::Edge)
                && let Some((point, s)) = closest_in_plane(p, a, b, &line_context)
            {
                push(SnapKind::Edge, Some(id), Some(s), point, true)?;
            }
        }
        if features.body == BodyKind::Member && !seen.contains(&entry.id) {
            // Face roles 4 and 5 are `f.z0` (at the axis start) and `f.z1` (at its end).
            let start = features.face_centre(4).ok_or_else(uncertain)?;
            let end = features.face_centre(5).ok_or_else(uncertain)?;
            if query.kinds.contains(&SnapKind::AxisEnd) {
                push(SnapKind::AxisEnd, None, Some(0.0), start, false)?;
                push(SnapKind::AxisEnd, None, Some(1.0), end, false)?;
            }
            if query.kinds.contains(&SnapKind::Axis)
                && let Some((point, s)) = closest_in_plane(p, start, end, &line_context)
            {
                push(SnapKind::Axis, None, Some(s), point, false)?;
            }
            if query.kinds.contains(&SnapKind::Center) || query.kinds.contains(&SnapKind::Midpoint)
            {
                let kind = if query.kinds.contains(&SnapKind::Center) {
                    SnapKind::Center
                } else {
                    SnapKind::Midpoint
                };
                push(kind, None, Some(0.5), scale(add(start, end), 0.5), false)?;
            }
        }
        if candidates.len() > KEEP {
            truncated |= keep_best(&mut candidates, max, snap_order);
        }
    }
    for axis in context.member_axes {
        for pair in axis.points_mm.windows(2) {
            let [a, b] = pair else { continue };
            let mut push_axis = |kind, point, parameter| {
                if !context.allows(kind, SnapOrigin::Reference) {
                    return;
                }
                if let Some(distance) = snap_distance(p, point, band, &line_context) {
                    candidates.push(SnapCandidate {
                        grid: None,
                        element_id: axis.element_id,
                        kind,
                        feature_id: None,
                        axis_parameter: Some(parameter),
                        point_world_mm: point,
                        distance_mm: distance,
                    });
                }
            };
            if query.kinds.contains(&SnapKind::AxisEnd) {
                push_axis(SnapKind::AxisEnd, *a, 0.0);
                push_axis(SnapKind::AxisEnd, *b, 1.0);
            }
            for kind in [SnapKind::Center, SnapKind::Midpoint] {
                if query.kinds.contains(&kind) {
                    push_axis(kind, scale(add(*a, *b), 0.5), 0.5);
                }
            }
            if query.kinds.contains(&SnapKind::Axis)
                && let Some((point, s)) = closest_in_plane(p, *a, *b, &line_context)
            {
                push_axis(SnapKind::Axis, point, s);
            }
            if candidates.len() > KEEP {
                truncated |= keep_best(&mut candidates, max, snap_order);
            }
        }
    }
    // Construction objects (T02): helper points, lines, circles and planes as snap targets.
    // Their geometry is authored in world millimetres, so no placement is applied.
    for object in context.construction {
        let mut push = |kind, point: V3, parameter: Option<f64>| -> Result<(), ViewError> {
            if !context.allows(kind, SnapOrigin::Construction) {
                return Ok(());
            }
            if !(finite(point)) {
                return Err(uncertain());
            }
            if let Some(distance) = snap_distance(p, point, band, context) {
                candidates.push(SnapCandidate {
                    grid: None,
                    element_id: object.id,
                    kind,
                    feature_id: None,
                    axis_parameter: parameter,
                    point_world_mm: point,
                    distance_mm: distance,
                });
                if candidates.len() > KEEP {
                    truncated |= keep_best(&mut candidates, max, snap_order);
                }
            }
            Ok(())
        };
        match object.geometry {
            beamcraft_model::construction::ConstructionGeometry::Point { point_mm } => {
                if query.kinds.contains(&SnapKind::ConstructionPoint) {
                    push(SnapKind::ConstructionPoint, point_mm, None)?;
                }
            }
            beamcraft_model::construction::ConstructionGeometry::Line { start_mm, end_mm } => {
                if query.kinds.contains(&SnapKind::ConstructionEnd) {
                    push(SnapKind::ConstructionEnd, start_mm, Some(0.0))?;
                    push(SnapKind::ConstructionEnd, end_mm, Some(1.0))?;
                }
                if query.kinds.contains(&SnapKind::Midpoint) {
                    // The plain segment midpoint, as for physical edges; the plane filter
                    // admits it only when it lies on the working plane.
                    push(
                        SnapKind::Midpoint,
                        scale(add(start_mm, end_mm), 0.5),
                        Some(0.5),
                    )?;
                }
                if query.kinds.contains(&SnapKind::ConstructionLine)
                    && let Some((point, s)) = closest_in_plane(p, start_mm, end_mm, context)
                {
                    push(SnapKind::ConstructionLine, point, Some(s))?;
                }
            }
            beamcraft_model::construction::ConstructionGeometry::Circle {
                centre_mm,
                axis,
                radius_mm,
            } => {
                if query.kinds.contains(&SnapKind::ConstructionCenter) {
                    push(SnapKind::ConstructionCenter, centre_mm, None)?;
                }
                if query.kinds.contains(&SnapKind::ConstructionCircle) {
                    let n = normalized(axis).ok_or_else(uncertain)?;
                    let radial = sub(sub(p, centre_mm), scale(n, dot(sub(p, centre_mm), n)));
                    let length = norm(radial);
                    let direction = if length > PARALLEL {
                        scale(radial, 1.0 / length)
                    } else {
                        // The query sits on the circle's axis: every circumference point is
                        // equally near, and the deterministic basis below names one of them.
                        perpendicular(n).ok_or_else(uncertain)?
                    };
                    push(
                        SnapKind::ConstructionCircle,
                        add(centre_mm, scale(direction, radius_mm)),
                        None,
                    )?;
                }
            }
            beamcraft_model::construction::ConstructionGeometry::Plane { point_mm, normal } => {
                if query.kinds.contains(&SnapKind::ConstructionPlane) {
                    let n = normalized(normal).ok_or_else(uncertain)?;
                    push(
                        SnapKind::ConstructionPlane,
                        sub(p, scale(n, dot(sub(p, point_mm), n))),
                        None,
                    )?;
                }
            }
        }
    }
    truncated |= keep_best(&mut candidates, max, snap_order);
    Ok(SnapResult {
        token: snapshot.token().clone(),
        candidates,
        truncated,
        skipped,
    })
}

/// Snap against engineering bodies and a complete pinned grid set, with an optional visible-id filter.
pub fn snap_with_grids(
    snapshot: &ViewSnapshot,
    query: &SnapQuery,
    grids: &[beamcraft_model::grid::Grid],
    visible: Option<&std::collections::BTreeSet<ElementId>>,
) -> Result<SnapResult, ViewError> {
    crate::grid_query::validate(grids).map_err(|_| input())?;
    let grids = grids
        .iter()
        .filter(|g| visible.is_none_or(|v| v.contains(&g.id)))
        .cloned()
        .collect::<Vec<_>>();
    if visible.is_some_and(|v| v.len() > 64) {
        return Err(limit());
    }
    snap_with_context(
        snapshot,
        query,
        &SnapContext {
            grids: &grids,
            ..Default::default()
        },
    )
}

/// Resolve body, reference-axis and grid snaps at one pinned construction context.
pub fn snap_with_context(
    snapshot: &ViewSnapshot,
    query: &SnapQuery,
    context: &SnapContext<'_>,
) -> Result<SnapResult, ViewError> {
    use crate::grid_query::{closest, intersection, local_to_world, segments};
    let grids = context.grids;
    crate::grid_query::validate(grids).map_err(|_| input())?;
    let mut result = snap_bodies(snapshot, query, context)?;
    let max = usize::try_from(query.max_hits).map_err(|_| limit())?;
    let band = query.radius_mm + EPS_PICK_MM;
    let [px, py, pz] = query.point_mm;
    for grid in grids {
        let p = crate::grid_edit::world_to_local(grid, [px, py]);
        let lines = segments(grid).map_err(|_| input())?;
        let nearby = lines
            .iter()
            .filter(|l| {
                let [x, y] = closest(l, p);
                let [lx, ly] = p;
                (x - lx).hypot(y - ly) <= band
            })
            .collect::<Vec<_>>();
        let mut push = |kind,
                        a: &crate::grid_query::GridSegment,
                        b: Option<&crate::grid_query::GridSegment>,
                        point| {
            if !context.allows(kind, SnapOrigin::Grid) {
                return;
            }
            let [x, y] = local_to_world(grid, point);
            // Grid guides are vertical: intersect their world XY coordinate with the working
            // plane instead of assigning the cursor height (wrong on an inclined plane).
            let point = match context.plane.or(context.guide_plane) {
                Some(plane) => plane
                    .ray_point([x, y, 0.0], [0.0, 0.0, 1.0])
                    .or_else(|| plane.ray_point([x, y, 0.0], [0.0, 0.0, -1.0])),
                None => Some([x, y, pz]),
            };
            let Some(point) = point else { return };
            let distance = norm(sub(point, query.point_mm));
            if distance <= band {
                result.candidates.push(SnapCandidate {
                    element_id: grid.id,
                    kind,
                    feature_id: None,
                    axis_parameter: None,
                    point_world_mm: point,
                    distance_mm: distance,
                    grid: Some(GridSnapIdentity {
                        axis_id: a.axis_id,
                        other_axis_id: b.map(|l| l.axis_id),
                        label: a.label.clone(),
                        other_label: b.map(|l| l.label.clone()),
                    }),
                });
                // Retain at most two result pages, never the full cross product.
                if result.candidates.len() > max.saturating_mul(2) {
                    result.truncated |= keep_best(&mut result.candidates, max, snap_order);
                }
            }
        };
        for line in &nearby {
            if query.kinds.contains(&SnapKind::Midpoint) {
                let [ax, ay] = line.start;
                let [bx, by] = line.end;
                push(
                    SnapKind::Midpoint,
                    line,
                    None,
                    [(ax + bx) * 0.5, (ay + by) * 0.5],
                );
                // A grid guide can cross many bays: each adjacent pair of finite crossings
                // defines its own span midpoint, independently of the full guide midpoint.
                let [dx, dy] = [bx - ax, by - ay];
                let mut crossings = lines
                    .iter()
                    .filter(|other| other.family != line.family)
                    .filter_map(|other| intersection(line, other))
                    .collect::<Vec<_>>();
                crossings.sort_by(|[x, y], [u, v]| {
                    ((x - ax) * dx + (y - ay) * dy).total_cmp(&((u - ax) * dx + (v - ay) * dy))
                });
                crossings.dedup_by(|a, b| a == b);
                for pair in crossings.windows(2) {
                    if let [[x, y], [u, v]] = pair {
                        let midpoint = [(x + u) * 0.5, (y + v) * 0.5];
                        let full = [(ax + bx) * 0.5, (ay + by) * 0.5];
                        if midpoint != full {
                            push(SnapKind::Midpoint, line, None, midpoint);
                        }
                    }
                }
            }
            if query.kinds.contains(&SnapKind::GridLine) {
                push(SnapKind::GridLine, line, None, closest(line, p));
            }
            if query.kinds.contains(&SnapKind::GridEnd) {
                push(SnapKind::GridEnd, line, None, line.start);
                push(SnapKind::GridEnd, line, None, line.end);
            }
        }
        if query.kinds.contains(&SnapKind::GridIntersection) {
            for u in nearby.iter().filter(|l| l.family == 0) {
                for v in nearby.iter().filter(|l| l.family == 1) {
                    if let Some(point) = intersection(u, v) {
                        push(SnapKind::GridIntersection, u, Some(v), point);
                    }
                }
            }
        }
    }
    if query.kinds.contains(&SnapKind::Perpendicular)
        && let Some(from) = context.from
    {
        perpendicular_candidates(&mut result, query, context, from, band)?;
    }
    result.truncated |= keep_best(&mut result.candidates, max, snap_order);
    clean_snap_points(&mut result);
    Ok(result)
}

/// The foot of the perpendicular from `from` on `[a, b]`, with its parameter along the segment,
/// when it falls inside the segment.
fn perpendicular_foot(
    from: V3,
    a: V3,
    b: V3,
    projection: Option<crate::work_plane::WorkPlane>,
) -> Option<(V3, f64)> {
    let d = sub(b, a);
    let along = projection.map_or(d, |plane| {
        let n = plane.normal();
        sub(d, scale(n, dot(d, n)))
    });
    let length = dot(along, along);
    if !(length > EPS_PICK_MM * EPS_PICK_MM && length.is_finite()) {
        return None;
    }
    let t = dot(sub(from, a), along) / length;
    (0.0..=1.0).contains(&t).then(|| (add(a, scale(d, t)), t))
}

/// Perpendicular candidates from `from` on every member reference axis segment and every grid
/// segment whose foot lies within the query band: a beam square to a beam or to a grid line.
fn perpendicular_candidates(
    result: &mut SnapResult,
    query: &SnapQuery,
    context: &SnapContext<'_>,
    from: V3,
    band: f64,
) -> Result<(), ViewError> {
    if !from.iter().all(|v| v.is_finite()) {
        return Err(input());
    }
    let line_context = context.line_context();
    let push = |result: &mut SnapResult, element_id, grid: Option<GridSnapIdentity>, foot, t| {
        let candidate_context = if grid.is_some() {
            context
        } else {
            &line_context
        };
        if let Some(distance) = snap_distance(query.point_mm, foot, band, candidate_context) {
            result.candidates.push(SnapCandidate {
                grid,
                element_id,
                kind: SnapKind::Perpendicular,
                feature_id: None,
                axis_parameter: Some(t),
                point_world_mm: foot,
                distance_mm: distance,
            });
        }
    };
    if context.allows(SnapKind::Perpendicular, SnapOrigin::Reference) {
        for axis in context.member_axes {
            for pair in axis.points_mm.windows(2) {
                let (Some(a), Some(b)) = (pair.first(), pair.get(1)) else {
                    continue;
                };
                if let Some((foot, t)) = perpendicular_foot(from, *a, *b, context.line_projection) {
                    push(result, axis.element_id, None, foot, t);
                }
            }
        }
    }
    if context.allows(SnapKind::Perpendicular, SnapOrigin::Grid) {
        use crate::grid_query::{local_to_world, segments};
        for grid in context.grids {
            for line in segments(grid).map_err(|_| input())? {
                // Grid guides are vertical planes: the foot is taken in plan at the height of
                // the last point, as a beam drawn square to a grid line expects.
                let [ax, ay] = local_to_world(grid, line.start);
                let [bx, by] = local_to_world(grid, line.end);
                let z = from[2];
                if let Some((foot, t)) = perpendicular_foot(from, [ax, ay, z], [bx, by, z], None) {
                    let identity = GridSnapIdentity {
                        axis_id: line.axis_id,
                        other_axis_id: None,
                        label: line.label.clone(),
                        other_label: None,
                    };
                    push(result, grid.id, Some(identity), foot, t);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::element::ElementKind;
    use crate::limits::Limits;
    use crate::query::snapshot::ViewPin;
    use crate::scene::{SceneElement, SceneMesh};
    use crate::synthetic::plate_scene;
    use beamcraft_geom::{Point3, Translation3};
    use beamcraft_kernel::trimesh::TriMesh;
    use beamcraft_model::digest::Sha256;

    fn snapshot(count: u32) -> ViewSnapshot {
        let pin = ViewPin::new(Sha256::digest(b"v04").unwrap(), 1);
        ViewSnapshot::build(pin, plate_scene(count, false).unwrap(), &Limits::default()).unwrap()
    }

    /// A triangular prism, 200 x 100 x 10 mm at the origin: a real closed kernel mesh that is
    /// not the canonical box, so its body has no FeatureIds.
    fn prism_mesh() -> SceneMesh {
        let mesh = TriMesh::from_buffers(
            &[
                [0.0, 0.0, 0.0],
                [200.0, 0.0, 0.0],
                [0.0, 100.0, 0.0],
                [0.0, 0.0, 10.0],
                [200.0, 0.0, 10.0],
                [0.0, 100.0, 10.0],
            ],
            &[
                [0, 2, 1],
                [3, 4, 5],
                [0, 1, 4],
                [0, 4, 3],
                [1, 2, 5],
                [1, 5, 4],
                [2, 0, 3],
                [2, 3, 5],
            ],
        )
        .unwrap();
        let blob = mesh.to_blob();
        SceneMesh::new(
            blob.clone(),
            Sha256::digest(&blob).unwrap(),
            mesh.vertices()
                .iter()
                .map(|p| Point3::new(p[0], p[1], p[2]))
                .collect(),
        )
    }

    fn prism_scene() -> ViewSnapshot {
        let pin = ViewPin::new(Sha256::digest(b"v04").unwrap(), 1);
        let element = SceneElement::new(
            ElementId::parse("01990000-0000-7000-8000-00000000face").unwrap(),
            ElementKind::Plate,
            Translation3::new(1000.0, 2000.0, 0.0).unwrap(),
            prism_mesh(),
        );
        ViewSnapshot::build(pin, vec![element], &Limits::default()).unwrap()
    }

    fn reference_scene() -> ViewSnapshot {
        let pin = ViewPin::new(Sha256::digest(b"v04").unwrap(), 1);
        let element = SceneElement::new(
            ElementId::parse("01990000-0000-7000-8000-00000000face").unwrap(),
            ElementKind::Reference,
            Translation3::new(1000.0, 2000.0, 0.0).unwrap(),
            prism_mesh(),
        );
        ViewSnapshot::build(pin, vec![element], &Limits::default()).unwrap()
    }

    #[test]
    fn a_foreign_body_is_picked_only_when_the_query_asks_for_it() {
        let s = reference_scene();
        let (min, max) = bounds(&s, 0);
        let above = [
            (min[0] + max[0]) / 2.0,
            (min[1] + max[1]) / 2.0,
            max[2] + 50.0,
        ];
        let mut ray = RayPick::new(above, [0.0, 0.0, -1.0], vec![FeatureKind::Face]);
        // The engineering pick keeps the foreign body out: it is named a skip, not a hit (R01).
        let engineering = pick(&s, &PickQuery::Ray(ray.clone())).unwrap();
        assert!(engineering.hits.is_empty());
        assert_eq!(engineering.skipped, [s.elements()[0].id]);
        // The display pick of a read-only file asks for it: the mesh names the body, an
        // element-level hit with no FeatureId (foreign bodies carry no engineering faces).
        ray.include_reference = true;
        let display = pick(&s, &PickQuery::Ray(ray)).unwrap();
        assert!(display.skipped.is_empty());
        assert_eq!(display.hits.len(), 1);
        let hit = &display.hits[0];
        assert_eq!(hit.element_id, s.elements()[0].id);
        assert_eq!(hit.feature_id, None);
        assert_eq!(hit.feature_kind, FeatureKind::Face);
        assert_eq!(hit.point_world_mm, [above[0], above[1], max[2]]);
        assert_eq!(hit.t_mm, Some(50.0));
    }

    fn bounds(s: &ViewSnapshot, i: usize) -> ([f64; 3], [f64; 3]) {
        let b = s.elements()[i].full.world_bounds;
        (b.min, b.max)
    }

    #[test]
    fn a_vertical_ray_hits_the_top_face_first_and_the_bottom_only_from_behind() {
        let s = snapshot(1);
        let (min, max) = bounds(&s, 0);
        let centre = [
            (min[0] + max[0]) / 2.0,
            (min[1] + max[1]) / 2.0,
            max[2] + 100.0,
        ];
        let ray = RayPick::new(centre, [0.0, 0.0, -1.0], vec![FeatureKind::Face]);
        let result = pick(&s, &PickQuery::Ray(ray.clone())).unwrap();
        assert_eq!(result.hits.len(), 1);
        let top = &result.hits[0];
        assert!(
            top.feature_id
                .as_ref()
                .unwrap()
                .to_string()
                .ends_with(":plate:f.z1")
        );
        assert_eq!(top.t_mm, Some(100.0));
        assert_eq!(top.normal_world, Some([0.0, 0.0, 1.0]));
        assert!(!top.back_facing && !top.boundary);
        let both = pick(
            &s,
            &PickQuery::Ray(RayPick {
                include_backfaces: true,
                ..ray
            }),
        )
        .unwrap();
        assert_eq!(both.hits.len(), 2);
        assert!(both.hits[1].back_facing);
        assert!(
            both.hits[1]
                .feature_id
                .as_ref()
                .unwrap()
                .to_string()
                .ends_with(":plate:f.z0")
        );
    }

    #[test]
    fn edge_and_vertex_bands_are_inclusive_at_eps_and_clamp_t_at_the_segment_end() {
        let s = snapshot(1);
        let (_, max) = bounds(&s, 0);
        // A ray that stops 0.0009 mm before the top corner: the vertex qualifies by distance to
        // the segment end, t is the end, never extended.
        let origin = [max[0], max[1], max[2] + 10.0];
        let mut ray = RayPick::new(origin, [0.0, 0.0, -1.0], vec![FeatureKind::Vertex]);
        ray.t_max_mm = 10.0 - 0.0009;
        let hits = pick(&s, &PickQuery::Ray(ray.clone())).unwrap().hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].t_mm, Some(ray.t_max_mm));
        assert!(
            hits[0]
                .feature_id
                .as_ref()
                .unwrap()
                .to_string()
                .ends_with(":plate:v.x1.y1.z1")
        );
        ray.t_max_mm = 10.0 - 0.0011;
        assert!(pick(&s, &PickQuery::Ray(ray)).unwrap().hits.is_empty());
        // Point form: an edge just inside the band qualifies, just outside it does not (a point
        // at exactly 0.001 mm is not representable at this magnitude).
        let (min, max) = bounds(&s, 0);
        let mid_x = (min[0] + max[0]) / 2.0;
        let near = PointPick::new([mid_x, max[1] + 0.0009, max[2]], vec![FeatureKind::Edge]);
        let hits = pick(&s, &PickQuery::Point(near)).unwrap().hits;
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0]
                .feature_id
                .as_ref()
                .unwrap()
                .to_string()
                .ends_with(":plate:e.y1.z1")
        );
        let far = PointPick::new([mid_x, max[1] + 0.0011, max[2]], vec![FeatureKind::Edge]);
        assert!(pick(&s, &PickQuery::Point(far)).unwrap().hits.is_empty());
    }

    #[test]
    fn hits_are_ordered_truncated_and_carry_no_index() {
        let s = snapshot(3);
        let (min, _) = bounds(&s, 0);
        let (_, max) = bounds(&s, 2);
        // A ray along all three plates' bottom-front edge line collects many features.
        let ray = RayPick {
            radius_mm: 1.0,
            max_hits: 5,
            ..RayPick::new(
                [min[0] - 10.0, min[1], min[2]],
                [1.0, 0.0, 0.0],
                vec![FeatureKind::Edge, FeatureKind::Vertex],
            )
        };
        let result = pick(&s, &PickQuery::Ray(ray)).unwrap();
        assert_eq!(result.hits.len(), 5);
        assert!(result.truncated);
        for pair in result.hits.windows(2) {
            assert_ne!(order(&pair[0], &pair[1]), Ordering::Greater);
        }
        assert!(max[0] > min[0]);
    }

    #[test]
    fn inputs_are_validated_before_any_scan() {
        let s = snapshot(1);
        let code = |q: PickQuery| pick(&s, &q).unwrap_err().code();
        let ray = RayPick::new([0.0; 3], [0.0, 0.0, 1.0], vec![FeatureKind::Face]);
        let with = |f: &dyn Fn(&mut RayPick)| {
            let mut r = ray.clone();
            f(&mut r);
            PickQuery::Ray(r)
        };
        assert_eq!(
            code(with(&|r| r.origin_mm[0] = f64::NAN)),
            ViewCode::NonFinite
        );
        assert_eq!(code(with(&|r| r.max_hits = 65)), ViewCode::PickLimit);
        assert_eq!(
            code(with(&|r| r.radius_mm = 1_000_001.0)),
            ViewCode::PickLimit
        );
        for bad in [
            with(&|r| r.max_hits = 0),
            with(&|r| r.radius_mm = -1.0),
            with(&|r| r.t_max_mm = -1.0),
            with(&|r| r.direction = [0.0, 0.0, 1e-7]),
            with(&|r| r.targets.clear()),
            with(&|r| r.targets.push(FeatureKind::Face)),
            with(&|r| r.origin_mm[2] = 4.1e9),
        ] {
            assert_eq!(code(bad), ViewCode::PickInputInvalid);
        }
    }

    #[test]
    fn snap_finds_vertices_and_skips_plates_for_axes() {
        let s = snapshot(1);
        let (_, max) = bounds(&s, 0);
        let query = SnapQuery {
            point_mm: [max[0] + 0.5, max[1], max[2]],
            radius_mm: 1.0,
            kinds: vec![SnapKind::Vertex, SnapKind::Axis, SnapKind::AxisEnd],
            max_hits: 8,
        };
        let result = snap(&s, &query).unwrap();
        assert_eq!(result.candidates.len(), 1);
        let c = &result.candidates[0];
        assert_eq!(c.kind, SnapKind::Vertex);
        assert_eq!(c.point_world_mm, max);
        assert_eq!(c.distance_mm, 0.5);
        let repeated = SnapQuery {
            kinds: vec![SnapKind::Axis, SnapKind::Axis],
            ..query
        };
        assert_eq!(
            snap(&s, &repeated).unwrap_err().code(),
            ViewCode::PickInputInvalid
        );
    }

    /// One helper of each kind, at fixed world coordinates away from the plate bodies. The
    /// plane sits at z = 5000 so it does not underlie the other helpers.
    fn helpers() -> Vec<beamcraft_model::construction::ConstructionObject> {
        use beamcraft_model::construction::ConstructionGeometry as G;
        let object =
            |n: u32, name: &str, geometry| beamcraft_model::construction::ConstructionObject {
                id: ElementId::parse(&format!("01990000-0000-7000-8000-{n:012x}")).unwrap(),
                name: name.to_owned(),
                geometry,
            };
        vec![
            object(
                1,
                "P",
                G::Point {
                    point_mm: [5000.0, 0.0, 0.0],
                },
            ),
            object(
                2,
                "L",
                G::Line {
                    start_mm: [10_000.0, 0.0, 0.0],
                    end_mm: [10_000.0, 2000.0, 0.0],
                },
            ),
            object(
                3,
                "C",
                G::Circle {
                    centre_mm: [20_000.0, 0.0, 0.0],
                    axis: [0.0, 0.0, 3.0],
                    radius_mm: 500.0,
                },
            ),
            object(
                4,
                "F",
                G::Plane {
                    point_mm: [30_000.0, 0.0, 5000.0],
                    normal: [0.0, 0.0, 2.0],
                },
            ),
        ]
    }

    fn helper_context<'a>(
        objects: &'a [beamcraft_model::construction::ConstructionObject],
    ) -> SnapContext<'a> {
        SnapContext {
            construction: objects,
            ..Default::default()
        }
    }

    #[test]
    fn helper_points_lines_circles_and_planes_supply_their_kinds() {
        let s = snapshot(1);
        let helpers = helpers();
        let context = helper_context(&helpers);
        let kinds = vec![
            SnapKind::ConstructionPoint,
            SnapKind::ConstructionEnd,
            SnapKind::ConstructionLine,
            SnapKind::ConstructionCenter,
            SnapKind::ConstructionCircle,
            SnapKind::ConstructionPlane,
        ];
        // Off the helper point: only that point is inside the band.
        let query = SnapQuery {
            point_mm: [5000.4, 0.0, 0.0],
            radius_mm: 1.0,
            kinds: kinds.clone(),
            max_hits: 16,
        };
        let result = snap_with_context(&s, &query, &context).unwrap();
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].kind, SnapKind::ConstructionPoint);
        assert_eq!(result.candidates[0].point_world_mm, [5000.0, 0.0, 0.0]);
        assert_eq!(result.candidates[0].element_id, helpers[0].id);
        // Near the line's start: the query lies on the line, so the nearest line point is at
        // distance zero and orders ahead of the start end at 0.4; the midpoint and the far
        // end are out of the band.
        let query = SnapQuery {
            point_mm: [10_000.0, 0.4, 0.0],
            radius_mm: 1.0,
            kinds,
            max_hits: 16,
        };
        let result = snap_with_context(&s, &query, &context).unwrap();
        assert_eq!(result.candidates.len(), 2, "{:?}", result.candidates);
        assert_eq!(result.candidates[0].kind, SnapKind::ConstructionLine);
        assert_eq!(result.candidates[0].point_world_mm, [10_000.0, 0.4, 0.0]);
        assert_eq!(result.candidates[1].kind, SnapKind::ConstructionEnd);
        assert_eq!(result.candidates[1].axis_parameter, Some(0.0));
        assert_eq!(result.candidates[1].point_world_mm, [10_000.0, 0.0, 0.0]);
        // At the line's middle, the midpoint kind is available.
        let query = SnapQuery {
            point_mm: [10_000.0, 1000.4, 0.0],
            radius_mm: 1.0,
            kinds: vec![SnapKind::Midpoint],
            max_hits: 16,
        };
        let result = snap_with_context(&s, &query, &context).unwrap();
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].kind, SnapKind::Midpoint);
        assert_eq!(result.candidates[0].point_world_mm, [10_000.0, 1000.0, 0.0]);
        // The circle supplies its centre and the nearest circumference point; each is found
        // from its own neighbourhood.
        let query = SnapQuery {
            point_mm: [20_000.0, 499.5, 0.0],
            radius_mm: 1.0,
            kinds: vec![SnapKind::ConstructionCircle],
            max_hits: 16,
        };
        let result = snap_with_context(&s, &query, &context).unwrap();
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].kind, SnapKind::ConstructionCircle);
        assert_eq!(result.candidates[0].point_world_mm, [20_000.0, 500.0, 0.0]);
        let query = SnapQuery {
            point_mm: [20_000.4, 0.0, 0.0],
            radius_mm: 1.0,
            kinds: vec![SnapKind::ConstructionCenter],
            max_hits: 16,
        };
        let result = snap_with_context(&s, &query, &context).unwrap();
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].kind, SnapKind::ConstructionCenter);
        assert_eq!(result.candidates[0].point_world_mm, [20_000.0, 0.0, 0.0]);
        // The plane supplies the perpendicular foot of the query point.
        let query = SnapQuery {
            point_mm: [30_000.0, 0.0, 5000.4],
            radius_mm: 1.0,
            kinds: vec![SnapKind::ConstructionPlane],
            max_hits: 16,
        };
        let result = snap_with_context(&s, &query, &context).unwrap();
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].point_world_mm, [30_000.0, 0.0, 5000.0]);
    }

    #[test]
    fn construction_source_and_nearest_gates_run_before_truncation() {
        let s = snapshot(1);
        let helpers = helpers();
        // The construction source off: no helper candidate, even under a one-hit limit.
        let sources = SnapSources {
            construction: false,
            ..Default::default()
        };
        let query = SnapQuery {
            point_mm: [5000.4, 0.0, 0.0],
            radius_mm: 1.0,
            kinds: vec![SnapKind::ConstructionPoint, SnapKind::ConstructionEnd],
            max_hits: 1,
        };
        let result = snap_with_context(
            &s,
            &query,
            &SnapContext {
                construction: &helpers,
                sources,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(result.candidates.is_empty());
        // Nearest off, near the line's start: the discrete end stays, the continuous line
        // point is dropped before truncation can fill the page with it.
        let query = SnapQuery {
            point_mm: [10_000.0, 0.4, 0.0],
            radius_mm: 1.0,
            kinds: vec![SnapKind::ConstructionEnd, SnapKind::ConstructionLine],
            max_hits: 2,
        };
        let result = snap_with_context(
            &s,
            &query,
            &SnapContext {
                construction: &helpers,
                nearest: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].kind, SnapKind::ConstructionEnd);
        // A repeated helper identity is refused, not silently doubled.
        let mut doubled = helpers.clone();
        doubled.push(helpers[0].clone());
        assert_eq!(
            snap_with_context(
                &s,
                &SnapQuery {
                    kinds: vec![SnapKind::ConstructionPoint],
                    ..query
                },
                &helper_context(&doubled)
            )
            .unwrap_err()
            .code(),
            ViewCode::PickInputInvalid
        );
    }

    #[test]
    fn perpendicular_snaps_to_the_foot_from_the_last_point_on_a_grid_line() {
        use beamcraft_model::grid::{DrawnGridLine, Grid, GridFamily};
        let id = |n: u8| ElementId::parse(&format!("01990000-0000-7000-8000-{n:012x}")).unwrap();
        let grids = [Grid {
            id: id(1),
            name: "G".into(),
            translation_mm: [0.0, 0.0],
            orientation_zw: [0.0, 1.0],
            u: GridFamily::Drawn(vec![DrawnGridLine {
                axis_id: id(2),
                label: "1".into(),
                start_mm: [0.0, 0.0],
                end_mm: [0.0, 4000.0],
            }]),
            v: GridFamily::Drawn(vec![DrawnGridLine {
                axis_id: id(3),
                label: "A".into(),
                start_mm: [-1000.0, 5000.0],
                end_mm: [1000.0, 5000.0],
            }]),
        }];
        let s = snapshot(1);
        let query = SnapQuery {
            point_mm: [10.0, 2020.0, 0.0],
            radius_mm: 50.0,
            kinds: vec![SnapKind::Perpendicular],
            max_hits: 4,
        };
        let context = |from| SnapContext {
            grids: &grids,
            from,
            ..Default::default()
        };
        let result = snap_with_context(&s, &query, &context(Some([3000.0, 2000.0, 0.0]))).unwrap();
        assert_eq!(result.candidates.len(), 1, "{:?}", result.candidates);
        let hit = &result.candidates[0];
        assert_eq!(hit.kind, SnapKind::Perpendicular);
        assert_eq!(hit.point_world_mm, [0.0, 2000.0, 0.0]);
        assert_eq!(hit.axis_parameter, Some(0.5));
        assert_eq!(hit.grid.as_ref().map(|g| g.label.as_str()), Some("1"));
        // Without a last point, with the foot off the segment or out of the band: nothing.
        for from in [
            None,
            Some([3000.0, 6000.0, 0.0]),
            Some([3000.0, 3000.0, 0.0]),
        ] {
            let result = snap_with_context(&s, &query, &context(from)).unwrap();
            assert!(
                result.candidates.is_empty(),
                "{from:?}: {:?}",
                result.candidates
            );
        }
        // The grid gate closes it like every grid snap.
        let closed = SnapContext {
            sources: SnapSources {
                grids: false,
                ..SnapSources::default()
            },
            ..context(Some([3000.0, 2000.0, 0.0]))
        };
        assert!(
            snap_with_context(&s, &query, &closed)
                .unwrap()
                .candidates
                .is_empty()
        );
        assert_eq!(
            SnapKind::parse("perpendicular"),
            Some(SnapKind::Perpendicular)
        );
        assert_eq!(SnapKind::Perpendicular.as_str(), "perpendicular");
    }

    #[test]
    fn physical_edge_crossing_is_resolved_in_the_plane_before_result_truncation() {
        let s = snapshot(1);
        let (min, max) = bounds(&s, 0);
        let z = (min[2] + max[2]) * 0.5;
        let plane = crate::work_plane::WorkPlane::parallel("xy", z).unwrap();
        let query = SnapQuery {
            point_mm: [min[0] + 0.1, min[1] + 0.1, z],
            radius_mm: 1.0,
            kinds: vec![SnapKind::Vertex, SnapKind::Edge],
            max_hits: 1,
        };
        let result = snap_with_context(
            &s,
            &query,
            &SnapContext {
                plane: Some(plane),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].kind, SnapKind::Edge);
        assert_eq!(result.candidates[0].point_world_mm, [min[0], min[1], z]);
        assert_eq!(result.token, *s.token());
    }

    #[test]
    fn a_nearly_parallel_ray_keeps_its_interior_crossing() {
        // Edge along X; the ray crosses it at x = 5000 with a 5e-7 slope.
        let dir = [1.0, 5e-7, 0.0];
        let length = norm(dir);
        let u = scale(dir, 1.0 / length);
        let o = [0.0, -0.0025, 0.0];
        let (s, point, distance) =
            segment_segment(o, scale(u, 10_000.0), [0.0; 3], [10_000.0, 0.0, 0.0]);
        assert!(distance <= EPS_PICK_MM, "{distance}");
        assert!((s * 10_000.0 - 5000.0).abs() < 1e-3, "{s}");
        assert!((point[0] - 5000.0).abs() < 1e-3);
    }

    #[test]
    fn a_zero_parameter_tie_is_broken_by_local_id_not_by_the_sign_of_zero() {
        let s = snapshot(1);
        let (min, _) = bounds(&s, 0);
        // From the plate's minimum corner, inward along -X/+Y: f.x0 (back) and f.y0 (front)
        // are both hit at t = 0, one of them computed as -0.0.
        let ray = RayPick {
            include_backfaces: true,
            max_hits: 1,
            ..RayPick::new(min, [-1.0, 1.0, 0.0], vec![FeatureKind::Face])
        };
        let result = pick(&s, &PickQuery::Ray(ray)).unwrap();
        assert_eq!(result.hits.len(), 1);
        assert!(result.truncated);
        assert!(
            result.hits[0]
                .feature_id
                .as_ref()
                .unwrap()
                .to_string()
                .ends_with(":plate:f.x0")
        );
        assert_eq!(result.hits[0].t_mm.map(f64::is_sign_negative), Some(false));
    }

    #[test]
    fn a_body_without_box_features_is_picked_by_its_mesh() {
        let s = prism_scene();
        let id = s.elements()[0].id;
        assert!(!crate::query::feature::has_features(&s, &id));
        // A vertical ray onto the prism's top face: hit at the surface, named by its element
        // only. It is scanned, so it is not in `skipped`.
        let ray = RayPick::new(
            [1060.0, 2020.0, 100.0],
            [0.0, 0.0, -1.0],
            vec![FeatureKind::Face],
        );
        let result = pick(&s, &PickQuery::Ray(ray)).unwrap();
        assert!(result.skipped.is_empty());
        assert_eq!(result.hits.len(), 1);
        let hit = &result.hits[0];
        assert_eq!(hit.element_id, id);
        assert_eq!(hit.feature_id, None);
        assert_eq!(hit.feature_kind, FeatureKind::Face);
        assert_eq!(hit.t_mm, Some(90.0));
        assert_eq!(hit.point_world_mm, [1060.0, 2020.0, 10.0]);
        assert_eq!(hit.normal_world, Some([0.0, 0.0, 1.0]));
        assert!(!hit.back_facing && !hit.boundary);
        // From below, the bottom surface is a front face (its outward normal is -Z).
        let ray = RayPick::new(
            [1060.0, 2020.0, -100.0],
            [0.0, 0.0, 1.0],
            vec![FeatureKind::Face],
        );
        let hit = &pick(&s, &PickQuery::Ray(ray)).unwrap().hits[0];
        assert!(!hit.back_facing);
        assert_eq!(hit.point_world_mm, [1060.0, 2020.0, 0.0]);
        // A ray from inside the solid leaves through the far surface: a back-facing hit, and
        // with back faces excluded there is none.
        let ray = RayPick::new(
            [1060.0, 2020.0, 5.0],
            [0.0, 0.0, 1.0],
            vec![FeatureKind::Face],
        );
        assert!(
            pick(&s, &PickQuery::Ray(ray.clone()))
                .unwrap()
                .hits
                .is_empty()
        );
        let hit = &pick(
            &s,
            &PickQuery::Ray(RayPick {
                include_backfaces: true,
                ..ray
            }),
        )
        .unwrap()
        .hits[0];
        assert!(hit.back_facing);
        assert_eq!(hit.point_world_mm, [1060.0, 2020.0, 10.0]);
        // Inside the world bounds but beyond the slanted edge (the face covers x <= 200 - 2*y
        // at local y = 90): the ray finds nothing, and the element was still scanned.
        let ray = RayPick::new(
            [1100.0, 2090.0, 100.0],
            [0.0, 0.0, -1.0],
            vec![FeatureKind::Face],
        );
        let result = pick(&s, &PickQuery::Ray(ray)).unwrap();
        assert!(result.hits.is_empty() && result.skipped.is_empty());
        // Without the face target the mesh cannot be considered: the body is skipped, as in
        // the point form.
        let ray = RayPick::new(
            [1100.0, 2050.0, 100.0],
            [0.0, 0.0, -1.0],
            vec![FeatureKind::Edge],
        );
        let result = pick(&s, &PickQuery::Ray(ray)).unwrap();
        assert!(result.hits.is_empty() && result.skipped == [id]);
        let point = PointPick::new([1100.0, 2050.0, 10.0], vec![FeatureKind::Face]);
        let result = pick(&s, &PickQuery::Point(point)).unwrap();
        assert!(result.hits.is_empty() && result.skipped == [id]);
    }

    #[test]
    fn a_switch_that_is_off_removes_its_class_and_leaves_the_token_and_model_alone() {
        let s = snapshot(1);
        let (min, max) = bounds(&s, 0);
        let above = [
            (min[0] + max[0]) / 2.0,
            (min[1] + max[1]) / 2.0,
            max[2] + 50.0,
        ];
        let ray = RayPick::new(above, [0.0, 0.0, -1.0], vec![FeatureKind::Face]);
        let on = pick(&s, &PickQuery::Ray(ray.clone())).unwrap();
        assert_eq!(on.hits.len(), 1);
        // Parts off: the same query over the same snapshot selects nothing, names no skip and
        // answers at exactly the same token.
        let filter = SelectionFilter::ALL.with(SelectionClass::Parts, false);
        let mut off = ray.clone();
        off.selection = filter;
        let result = pick(&s, &PickQuery::Ray(off)).unwrap();
        assert!(result.hits.is_empty());
        assert!(result.skipped.is_empty());
        assert_eq!(result.token, on.token);
        // The point form honours the same switches.
        let mut point = PointPick::new([above[0], above[1], max[2]], vec![FeatureKind::Face]);
        point.selection = filter;
        assert!(pick(&s, &PickQuery::Point(point)).unwrap().hits.is_empty());
        // A switch that covers nothing (bolts today) removes no hit.
        let mut bolts_off = ray;
        bolts_off.selection = SelectionFilter::ALL.with(SelectionClass::Bolts, false);
        assert_eq!(pick(&s, &PickQuery::Ray(bolts_off)).unwrap().hits.len(), 1);
    }

    #[test]
    fn the_selection_switches_round_trip_tokens_cover_kinds_and_refuse_unknowns() {
        assert_eq!(SelectionFilter::default(), SelectionFilter::ALL);
        // Every switch on covers every registered kind except the read-only reference, which
        // no switch covers at all (R01; the pick refuses it before the filter), and the
        // bodyless annotation (D06): it has no surface a pick could address.
        assert!(!SelectionFilter::ALL.allows(ElementKind::Reference));
        assert!(!SelectionFilter::ALL.allows(ElementKind::Annotation));
        assert!(
            ElementKind::ALL
                .iter()
                .filter(|k| !matches!(*k, ElementKind::Reference | ElementKind::Annotation))
                .all(|k| SelectionFilter::ALL.allows(*k))
        );
        let excluded = "parts,grids,items,construction_objects";
        let filter = SelectionFilter::parse_excluded(excluded).unwrap();
        assert_eq!(
            filter.off_classes(),
            vec![
                SelectionClass::Parts,
                SelectionClass::Grids,
                SelectionClass::ConstructionObjects,
                SelectionClass::Items,
            ]
        );
        for (class, token) in SelectionClass::ALL.iter().map(|c| (*c, c.as_str())) {
            assert_eq!(SelectionClass::parse(token), Some(class));
            assert_eq!(SelectionClass::parse(token).unwrap().as_str(), token);
        }
        // Coverage: a part kind belongs to parts alone, a grid to grids, a connection to
        // assemblies; bolts, welds, holes and items cover no registered kind yet.
        let parts = SelectionFilter::ALL.with(SelectionClass::Parts, false);
        assert!(!parts.allows(ElementKind::Plate));
        assert!(parts.allows(ElementKind::Grid));
        assert!(parts.allows(ElementKind::Assembly));
        let grids = SelectionFilter::ALL.with(SelectionClass::Grids, false);
        assert!(!grids.allows(ElementKind::Grid));
        assert!(grids.allows(ElementKind::Beam));
        let assemblies = SelectionFilter::ALL.with(SelectionClass::Assemblies, false);
        assert!(!assemblies.allows(ElementKind::Connection));
        // Bolts, welds, holes and items cover no registered kind yet; construction objects
        // cover exactly the construction kind.
        let construction = SelectionFilter::ALL.with(SelectionClass::ConstructionObjects, false);
        assert!(!construction.allows(ElementKind::Construction));
        assert!(construction.allows(ElementKind::Plate));
        assert!(SelectionFilter::ALL.allows(ElementKind::Construction));
        for class in [
            SelectionClass::Bolts,
            SelectionClass::Welds,
            SelectionClass::Holes,
            SelectionClass::Items,
        ] {
            let without = SelectionFilter::ALL.with(class, false);
            assert!(
                ElementKind::ALL
                    .iter()
                    .filter(|k| !matches!(*k, ElementKind::Reference | ElementKind::Annotation))
                    .all(|k| without.allows(*k)),
                "{:?} covers nothing yet",
                class
            );
        }
        // The empty text excludes nothing, as `--exclude ""`.
        assert_eq!(
            SelectionFilter::parse_excluded("").unwrap(),
            SelectionFilter::ALL
        );
        assert_eq!(
            SelectionFilter::parse_excluded("weld").unwrap_err().code(),
            ViewCode::ArgumentInvalid
        );
        for bad in ["parts,", "welds,plates", "Parts", &"parts,".repeat(60)] {
            assert_eq!(
                SelectionFilter::parse_excluded(bad).unwrap_err().code(),
                ViewCode::ArgumentInvalid,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_grid_crossing_snap_carries_no_pick_ray_height_residue() {
        // Issue 611: with no work plane (a 3D view keeps the model's) the cursor is the pick
        // ray's hit on the slab's top face at z = 0 — `origin + t·direction`, which keeps a
        // ±2⁻³⁹-scale residue whose sign changes from run to run. The crossing snap adopted
        // that height as its z. It must not: on the axis-aligned plane the snapped point lies
        // exactly at 0, with no negative zero to leak into the saved model or a status line.
        // The cursor heights are the two reported values and `-0.0`, which exact equality
        // cannot tell from `0.0` — hence the ordered-bits comparison.
        use beamcraft_model::grid::{Grid, GridFamily, RegularGridFamily};
        let id = |n: u8| {
            ElementId::parse(&format!("01990000-0000-7000-8000-0000000004{n:02x}")).unwrap()
        };
        let regular = |expression: &str, positions: &[f64], ids: &[u8], labels: &[&str]| {
            GridFamily::Regular(RegularGridFamily {
                expression: expression.into(),
                axis_ids: ids.iter().map(|n| id(*n)).collect(),
                labels: labels.iter().map(|l| (*l).to_owned()).collect(),
                positions_mm: positions.to_vec(),
                span_mm: [0.0, 12000.0],
            })
        };
        let grid = Grid {
            id: id(1),
            name: "Main".into(),
            u: regular("0,6000", &[0.0, 6000.0], &[2, 3], &["1", "2"]),
            v: regular("0,5000", &[0.0, 5000.0], &[4, 5], &["A", "B"]),
            translation_mm: [0.0, 0.0],
            orientation_zw: [0.0, 1.0],
        };
        let s = snapshot(1);
        for z in [-1.8189894035458565e-12, 1.8189894035458565e-12, -0.0] {
            let query = SnapQuery {
                point_mm: [6000.0, 5000.0, z],
                radius_mm: 10.0,
                kinds: vec![SnapKind::GridIntersection],
                max_hits: 16,
            };
            let context = SnapContext {
                grids: std::slice::from_ref(&grid),
                ..Default::default()
            };
            let result = snap_with_context(&s, &query, &context).unwrap();
            assert_eq!(result.candidates.len(), 1, "cursor z = {z:?}");
            let point = result.candidates[0].point_world_mm;
            assert_eq!(
                point,
                [6000.0, 5000.0, 0.0],
                "the 2/B crossing kept the cursor's height residue {z:?}"
            );
            assert_eq!(
                point[2].total_cmp(&0.0),
                Ordering::Equal,
                "the height must be a positive zero, got {point:?}"
            );
        }
    }
}
