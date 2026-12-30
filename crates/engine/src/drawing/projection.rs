// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! D02 orthographic wireframe and aligned projected dimension from semantic roles.
//!
//! D04 slice 2 adds two derived views over the same pinned snapshot: a section view cuts the
//! member wireframe with one axis-aligned half-space and carries the exact cut contour, and a
//! detail view magnifies one parent view's circular region at its own scale.

use super::{
    CutSide, DetailSpec, Drawing, MAX_PAPER_MM, Plane, SectionSpec, SourceModelPin, ViewSpec,
};
use crate::query::feature::{
    BodyKind, BoxFeatures, FeatureGeometry, FeatureId, FeatureKind, NamedFeatures, list_features,
    lookup_feature,
};
use crate::{ViewPin, ViewSnapshot};
use beamcraft_geom::tolerance::ABSOLUTE_FLOOR_MM;
use beamcraft_model::command::CommandError;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;

/// Signature of fixed-basis f64 projected-distance rules, including collapse tolerance.
pub const ALGORITHM: &str = "drawing-orthographic-box/1;collapse-mm=0.001;section=axis-half-space/1;detail=circle-magnify/1";

/// An explicit unresolved condition, with no successful numeric value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedReason {
    /// Selected owner was deleted or is absent.
    MissingOwner,
    /// Owner is not a member (nor a plate assembly subject) or has no named topology.
    UnsupportedBody,
    /// A retained semantic role no longer resolves; never repaired by index/nearest geometry.
    MissingFeature,
    /// Distinct anchors project to less than the 0.001 mm geometric floor.
    CollapsedProjection,
}

impl UnresolvedReason {
    /// Stable wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingOwner => "missing_owner",
            Self::UnsupportedBody => "unsupported_body",
            Self::MissingFeature => "missing_feature",
            Self::CollapsedProjection => "collapsed_projection",
        }
    }
}

/// One named edge in paper millimetres. Coincident projected edges are retained.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedEdge {
    /// Semantic source address, never a mesh/triangle index.
    pub feature: FeatureId,
    /// Projected endpoints in semantic order.
    pub paper_mm: [[f64; 2]; 2],
}

/// Body wireframe includes hidden/coincident edges; it is not hidden-line removal.
#[derive(Debug, Clone, PartialEq)]
pub enum BodyProjection {
    /// Twelve named edges in frozen role order.
    Resolved(Vec<ProjectedEdge>),
    /// No fabricated bounding-box projection.
    Unresolved(UnresolvedReason),
}

/// One member's resolved wireframe within a multi-element view, each edge keeping its
/// semantic feature address.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberBody {
    /// The member this wireframe belongs to.
    pub element: ElementId,
    /// The member's projected edges.
    pub edges: Vec<ProjectedEdge>,
}

/// The explicit unresolved state of an assembly view: the first member that failed, named.
#[derive(Debug, Clone, PartialEq)]
pub struct AssemblyUnresolved {
    /// The element that does not resolve at this source.
    pub element: ElementId,
    /// Why it does not resolve; never repaired by index/nearest geometry.
    pub reason: UnresolvedReason,
}

/// Every member of the document subject resolved, or the explicit unresolved state. A
/// multi-element view never draws a partial assembly: one unresolved member leaves the
/// whole view unresolved.
#[derive(Debug, Clone, PartialEq)]
pub enum MembersProjection {
    /// One body per document member, primary first, then the subjects in caller order.
    Resolved(Vec<MemberBody>),
    /// The first failing member and its reason.
    Unresolved(AssemblyUnresolved),
}

/// One member's resolved section geometry within a multi-element section view: the visible
/// half and the member's own closed cut contour.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberSection {
    /// The member this section body belongs to.
    pub element: ElementId,
    /// Wireframe edges of the visible half, clipped exactly like a single-member section.
    pub edges: Vec<ProjectedEdge>,
    /// The member's own cut contour in boundary order, paper millimetres, closed implicitly.
    /// Empty when the cut plane misses this member's box.
    pub cut_paper_mm: Vec<[f64; 2]>,
}

/// Every member's section geometry resolved, or the explicit unresolved state.
#[derive(Debug, Clone, PartialEq)]
pub enum MembersSectionProjection {
    /// One section body per document member, primary first, then the subjects in caller
    /// order.
    Resolved(Vec<MemberSection>),
    /// The first failing member and its reason.
    Unresolved(AssemblyUnresolved),
}

/// Every member's detail geometry resolved: the mapped per-member edges plus the detail's
/// own mapped region, whose ring the sheet draws as part of the detail's picture.
#[derive(Debug, Clone, PartialEq)]
pub struct MembersDetailGeometry {
    /// One mapped body per document member, primary first, then the subjects in caller
    /// order.
    pub members: Vec<MemberBody>,
    /// The mapped region centre in the detail's paper millimetres.
    pub region_center_mm: [f64; 2],
    /// The mapped region radius in the detail's paper millimetres.
    pub region_radius_mm: f64,
}

/// Every member of the document subject resolved in one detail view, or the explicit
/// unresolved state.
#[derive(Debug, Clone, PartialEq)]
pub enum MembersDetailProjection {
    /// The detail resolved at this exact source.
    Resolved(MembersDetailGeometry),
    /// The first failing member and its reason.
    Unresolved(AssemblyUnresolved),
}

/// Aligned dimension with a projected model-unit label, separate from paper size.
#[derive(Debug, Clone, PartialEq)]
pub struct DimensionGeometry {
    /// Source vertices after projection, paper scale and origin.
    pub anchors_paper_mm: [[f64; 2]; 2],
    /// Parallel offset line endpoints in paper millimetres.
    pub line_paper_mm: [[f64; 2]; 2],
    /// Projected distance before paper scale.
    pub projected_length_mm: f64,
    /// Bounded decimal label in millimetres; no fabricated position mark.
    pub label_mm: String,
}

/// New verified value or explicit unresolved state, never a cached old value.
#[derive(Debug, Clone, PartialEq)]
pub enum DimensionProjection {
    /// Dimension resolved at this exact source.
    Resolved(DimensionGeometry),
    /// Intent retains its references but has no successful measurement.
    Unresolved(UnresolvedReason),
}

/// Pure geometry at the captured source, independent of UI camera/buffers.
#[derive(Debug, Clone, PartialEq)]
pub struct Projection {
    /// Wireframe or its explicit unresolved state.
    pub body: BodyProjection,
    /// Dimension or its explicit unresolved state.
    pub dimension: DimensionProjection,
}

fn failure(code: ErrorCode, message: &'static str) -> CommandError {
    CommandError::new(code, "drawing_projection", message)
}

fn projected(plane: Plane, [x, y, z]: [f64; 3]) -> [f64; 2] {
    match plane {
        Plane::Front => [x, z],
        Plane::Top => [x, y],
        Plane::Right => [y, z],
    }
}

fn bounded([x, y]: [f64; 2]) -> Result<[f64; 2], CommandError> {
    if !x.is_finite() || !y.is_finite() {
        return Err(failure(
            ErrorCode::NonFiniteNumber,
            "projection produced a nonfinite number",
        ));
    }
    if x.abs() > MAX_PAPER_MM || y.abs() > MAX_PAPER_MM {
        return Err(failure(
            ErrorCode::LimitExceeded,
            "projected drawing exceeds the paper coordinate cap",
        ));
    }
    Ok([
        if x == 0.0 { 0.0 } else { x },
        if y == 0.0 { 0.0 } else { y },
    ])
}

fn place(
    plane: Plane,
    scale_denominator: f64,
    paper_origin_mm: [f64; 2],
    point: [f64; 3],
) -> Result<[f64; 2], CommandError> {
    let [x, y] = projected(plane, point);
    let [ox, oy] = paper_origin_mm;
    bounded([x / scale_denominator + ox, y / scale_denominator + oy])
}

fn paper(view: &ViewSpec, point: [f64; 3]) -> Result<[f64; 2], CommandError> {
    place(
        view.plane,
        view.scale_denominator,
        view.paper_origin_mm,
        point,
    )
}

fn paper_section(section: &SectionSpec, point: [f64; 3]) -> Result<[f64; 2], CommandError> {
    place(
        section.plane,
        section.scale_denominator,
        section.paper_origin_mm,
        point,
    )
}

fn unresolved(reason: UnresolvedReason) -> Projection {
    Projection {
        body: BodyProjection::Unresolved(reason),
        dimension: DimensionProjection::Unresolved(reason),
    }
}

/// Rejects a snapshot that does not carry the document's exact captured source. This is the
/// whole stale rule: a model change marks every view of the document stale together.
fn check_pin(source: &SourceModelPin, snapshot: &ViewSnapshot) -> Result<(), CommandError> {
    if snapshot.pin() != ViewPin::new(source.manifest, source.generation) {
        return Err(failure(
            ErrorCode::StaleWorkspace,
            "snapshot does not match the captured source pin",
        ));
    }
    Ok(())
}

/// The member's canonical box edges: each with its semantic address and world endpoints.
type MemberEdges = Vec<(FeatureId, [[f64; 3]; 2])>;

/// The member's wireframe: canonical box edges (the frozen twelve, drawn as they always
/// were) or the evaluated boundary of a reshaped body (whose degenerate projections draw
/// nothing and stay out of the picture).
/// How many boundary edges a reshaped member's honest wireframe may carry before it
/// stops fitting the bounded drawing surfaces. An audited cut or fitted end stays far
/// below it (a cut box draws some twenty edges); a body that outruns the budget — a
/// member with many holes — keeps the named-edge wireframe this change replaced, since
/// widening the downstream encodings' own budgets (the derived layer's byte cap) is an
/// owner decision, not this fix's.
const BOUNDARY_WIREFRAME_BUDGET: usize = 64;

enum MemberWireframe {
    /// The canonical box edges in frozen role order.
    Box(MemberEdges),
    /// The evaluated boundary of a reshaped body; edges that project to points are noise.
    Boundary(MemberEdges),
}

/// The member's wireframe as semantic (feature id, world endpoints) pairs, or the explicit
/// unresolved state. A member whose canonical box topology still holds draws its twelve named
/// box edges. A member the operations reshaped (a plane cut, a fitted end) no longer is that
/// box: drawing the surviving box edges would publish a fragment as if it were the member
/// (visual audit finding 1 — a cut beam exported as one line while the 3D view showed the
/// whole cut solid). Such a member draws the evaluated boundary of its own named faces
/// instead, each boundary edge addressed by its owning face; the wireframe then shows
/// exactly the solid the model carries, hidden and coincident edges included.
///
/// `subject` marks an assembly subject, which may also be a plate (fork issue 946: a joint's
/// end plate draws beside the members by the same rules). The primary place stays a member's.
fn member_edges(
    member: ElementId,
    subject: bool,
    snapshot: &ViewSnapshot,
) -> Result<MemberWireframe, UnresolvedReason> {
    let Some(owner) = snapshot.element(&member) else {
        return Err(UnresolvedReason::MissingOwner);
    };
    let body = BodyKind::of(owner.kind);
    if body != Some(BodyKind::Member) && !(subject && body == Some(BodyKind::Plate)) {
        return Err(UnresolvedReason::UnsupportedBody);
    }
    if BoxFeatures::world(snapshot, owner).is_none() {
        let named =
            NamedFeatures::world(snapshot, owner).ok_or(UnresolvedReason::UnsupportedBody)?;
        let boundary = face_boundary_edges(&named)?;
        if boundary.len() <= BOUNDARY_WIREFRAME_BUDGET {
            return Ok(MemberWireframe::Boundary(boundary));
        }
        // A drilled plate can have hundreds of edges. Resolve the same local and
        // world identities as lookup_feature without rebuilding both topologies
        // for every edge of the named wireframe.
        let local =
            NamedFeatures::local(snapshot, owner).ok_or(UnresolvedReason::MissingFeature)?;
        let mut edges = Vec::with_capacity(named.edges.len());
        for edge in &named.edges {
            if local.geometry(&edge.id).is_none() {
                return Err(UnresolvedReason::MissingFeature);
            }
            let Some(FeatureGeometry::Edge { ends, .. }) = named.geometry(&edge.id) else {
                return Err(UnresolvedReason::MissingFeature);
            };
            edges.push((edge.id.clone(), ends));
        }
        return Ok(MemberWireframe::Box(edges));
    }
    let Ok(features) = list_features(snapshot, &member) else {
        return Err(UnresolvedReason::UnsupportedBody);
    };
    let mut edges = Vec::with_capacity(12);
    for id in features
        .into_iter()
        .filter(|id| id.kind() == FeatureKind::Edge)
    {
        let Ok(found) = lookup_feature(snapshot, &id.to_string()) else {
            return Err(UnresolvedReason::MissingFeature);
        };
        let FeatureGeometry::Edge { ends, .. } = found.world else {
            return Err(UnresolvedReason::MissingFeature);
        };
        edges.push((id, ends));
    }
    Ok(MemberWireframe::Box(edges))
}

/// The evaluated boundary wireframe of a reshaped member: every named face's boundary
/// edges, deduplicated by geometry, each addressed by its owning face's `FeatureId`. A
/// body without named faces stays explicitly unresolved.
fn face_boundary_edges(named: &NamedFeatures) -> Result<MemberEdges, UnresolvedReason> {
    // Boundary edges are shared by two faces, so the same segment arrives twice; the
    // orientation-independent bit key deduplicates without fabricating addresses.
    let mut seen = std::collections::BTreeSet::new();
    let mut edges = Vec::new();
    for face in &named.faces {
        for ends in &face.boundary {
            let key = {
                let mut key = ends.map(|point| point.map(f64::to_bits));
                key.sort_unstable();
                key
            };
            if !seen.insert(key) {
                continue;
            }
            edges.push((face.id.clone(), *ends));
        }
    }
    if edges.is_empty() {
        return Err(UnresolvedReason::UnsupportedBody);
    }
    Ok(edges)
}

/// Projects one member's wireframe into the view's paper millimetres: the resolved edges,
/// the member's explicit unresolved reason, or a hard bounded-projection failure. The
/// boundary wireframe of a reshaped body drops edges that project to a point: they draw
/// nothing and only print zero-length segments into the picture (visual audit finding 1).
/// The canonical twelve keep the frozen contract exactly as it was.
fn member_projection(
    view: &ViewSpec,
    element: ElementId,
    subject: bool,
    snapshot: &ViewSnapshot,
) -> Result<Result<Vec<ProjectedEdge>, UnresolvedReason>, CommandError> {
    let world = match member_edges(element, subject, snapshot) {
        Ok(world) => world,
        Err(reason) => return Ok(Err(reason)),
    };
    let drop_degenerate = matches!(world, MemberWireframe::Boundary(_));
    let world = match world {
        MemberWireframe::Box(edges) | MemberWireframe::Boundary(edges) => edges,
    };
    let mut edges = Vec::with_capacity(world.len());
    for (id, ends) in world {
        let paper_mm = [paper(view, ends[0])?, paper(view, ends[1])?];
        let degenerate = {
            let [[ax, ay], [bx, by]] = paper_mm;
            (ax - bx).hypot(ay - by) < ABSOLUTE_FLOOR_MM
        };
        if !drop_degenerate || !degenerate {
            edges.push(ProjectedEdge {
                feature: id,
                paper_mm,
            });
        }
    }
    Ok(Ok(edges))
}

/// One view's body wireframe at the admitted intent's pin, or its explicit unresolved state.
/// All paper output is bounded.
fn body_edges(
    view: &ViewSpec,
    member: ElementId,
    snapshot: &ViewSnapshot,
) -> Result<BodyProjection, CommandError> {
    Ok(match member_projection(view, member, false, snapshot)? {
        Ok(edges) => BodyProjection::Resolved(edges),
        Err(reason) => BodyProjection::Unresolved(reason),
    })
}

/// Resolves one placed or primary view of an admitted document from its exact pinned snapshot:
/// the view shows exactly what its basis shows over the captured source, nothing more. A view
/// outside the document refuses; a stale snapshot refuses before geometry; missing or
/// unsupported geometry is explicitly unresolved. All paper output is bounded.
pub fn resolve_view(
    drawing: &Drawing,
    view: &ViewSpec,
    snapshot: &ViewSnapshot,
) -> Result<BodyProjection, CommandError> {
    let spec = drawing.spec();
    check_pin(&spec.source, snapshot)?;
    if *view != spec.view && !spec.views.contains(view) {
        return Err(failure(
            ErrorCode::InvalidArgument,
            "view does not belong to this document",
        ));
    }
    body_edges(view, spec.member, snapshot)
}

/// The document subject's members in drawing order: the primary member first, then the
/// assembly subjects in caller order.
fn document_members(drawing: &Drawing) -> impl Iterator<Item = ElementId> + '_ {
    let spec = drawing.spec();
    std::iter::once(spec.member).chain(spec.subjects.iter().copied())
}

/// Every member of the document subject projected into one view's paper: one body per
/// member, or the first failing member named. A multi-element view never draws a partial
/// assembly.
fn members_projection(
    view: &ViewSpec,
    drawing: &Drawing,
    snapshot: &ViewSnapshot,
) -> Result<MembersProjection, CommandError> {
    let count = 1 + drawing.spec().subjects.len();
    let mut members = Vec::with_capacity(count);
    for element in document_members(drawing) {
        match member_projection(view, element, element != drawing.spec().member, snapshot)? {
            Ok(edges) => members.push(MemberBody { element, edges }),
            Err(reason) => {
                return Ok(MembersProjection::Unresolved(AssemblyUnresolved {
                    element,
                    reason,
                }));
            }
        }
    }
    Ok(MembersProjection::Resolved(members))
}

/// Resolves every member of the document subject in one placed or primary view from the
/// exact pinned snapshot: one wireframe per member beside the others, each keeping its
/// semantic feature addresses. A view outside the document refuses; a stale snapshot
/// refuses before geometry; a member that does not resolve leaves the whole view
/// explicitly unresolved, named with its element. All paper output is bounded.
pub fn resolve_members(
    drawing: &Drawing,
    view: &ViewSpec,
    snapshot: &ViewSnapshot,
) -> Result<MembersProjection, CommandError> {
    let spec = drawing.spec();
    check_pin(&spec.source, snapshot)?;
    if *view != spec.view && !spec.views.contains(view) {
        return Err(failure(
            ErrorCode::InvalidArgument,
            "view does not belong to this document",
        ));
    }
    members_projection(view, drawing, snapshot)
}

/// Resolves the D02 document: the primary view's wireframe and its aligned dimension.
/// The body carries every document member's edges beside the others (empty subjects keep
/// the single-member contract); the dimension still binds the primary member's anchors.
pub fn resolve(drawing: &Drawing, snapshot: &ViewSnapshot) -> Result<Projection, CommandError> {
    let spec = drawing.spec();
    check_pin(&spec.source, snapshot)?;
    let body = match members_projection(&spec.view, drawing, snapshot)? {
        MembersProjection::Resolved(members) => BodyProjection::Resolved(
            members
                .into_iter()
                .flat_map(|member| member.edges)
                .collect(),
        ),
        // A view without its body never reports a successfully measured dimension: both share
        // the same explicit unresolved reason, exactly as the D02 contract resolved them.
        MembersProjection::Unresolved(state) => return Ok(unresolved(state.reason)),
    };
    projection_with_body(drawing, snapshot, body)
}

/// Resolves the D02 primary-member document preview: the primary view's wireframe of the
/// primary member only, and its aligned dimension. The derived drawing layer keeps this
/// exact D02 contract (one member, one dimension) while every sheet view draws the whole
/// assembly subject — the sheet exports are the complete drawing surface, and the derived
/// layer stays within its byte cap without growing the document store's reader budgets.
pub fn resolve_primary(
    drawing: &Drawing,
    snapshot: &ViewSnapshot,
) -> Result<Projection, CommandError> {
    let spec = drawing.spec();
    check_pin(&spec.source, snapshot)?;
    let body = body_edges(&spec.view, spec.member, snapshot)?;
    projection_with_body(drawing, snapshot, body)
}

/// Pairs one already-resolved body with the document's aligned dimension, or reports the
/// explicit unresolved state: a body without its dimension never measures successfully.
fn projection_with_body(
    drawing: &Drawing,
    snapshot: &ViewSnapshot,
    body: BodyProjection,
) -> Result<Projection, CommandError> {
    let spec = drawing.spec();
    let body = match body {
        BodyProjection::Resolved(edges) => BodyProjection::Resolved(edges),
        BodyProjection::Unresolved(reason) => return Ok(unresolved(reason)),
    };
    let [first, second] = &spec.dimension.anchors;
    let vertex = |id: &FeatureId| match lookup_feature(snapshot, &id.to_string()) {
        Ok(found) => match found.world {
            FeatureGeometry::Vertex { position } => Some(position),
            _ => None,
        },
        Err(_) => None,
    };
    let (Some(a), Some(b)) = (vertex(first), vertex(second)) else {
        return Ok(Projection {
            body,
            dimension: DimensionProjection::Unresolved(UnresolvedReason::MissingFeature),
        });
    };
    let [ax, ay] = projected(spec.view.plane, a);
    let [bx, by] = projected(spec.view.plane, b);
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx.hypot(dy);
    if !length.is_finite() {
        return Err(failure(
            ErrorCode::NonFiniteNumber,
            "dimension produced a nonfinite length",
        ));
    }
    if length < ABSOLUTE_FLOOR_MM {
        return Ok(Projection {
            body,
            dimension: DimensionProjection::Unresolved(UnresolvedReason::CollapsedProjection),
        });
    }
    let a_paper = paper(&spec.view, a)?;
    let b_paper = paper(&spec.view, b)?;
    let offset = spec.dimension.paper_offset_mm;
    let (ox, oy) = (-dy / length * offset, dx / length * offset);
    let line = |[x, y]: [f64; 2]| bounded([x + ox, y + oy]);
    Ok(Projection {
        body,
        dimension: DimensionProjection::Resolved(DimensionGeometry {
            anchors_paper_mm: [a_paper, b_paper],
            line_paper_mm: [line(a_paper)?, line(b_paper)?],
            projected_length_mm: length,
            label_mm: format!("{:.*}", usize::from(spec.dimension.decimal_places), length),
        }),
    })
}

/// One section view's resolved geometry: the visible-half wireframe and the exact cut contour.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionGeometry {
    /// Wireframe edges of the visible half, each clipped to the visible half-space and keeping
    /// its semantic feature address. A crossing edge ends exactly on the cut plane; an edge
    /// wholly behind the cut is dropped.
    pub edges: Vec<ProjectedEdge>,
    /// The cut contour in boundary order, paper millimetres, closed implicitly. Empty when the
    /// cut plane misses the member box.
    pub cut_paper_mm: Vec<[f64; 2]>,
}

/// New verified section geometry or the explicit unresolved state of the sectioned body.
#[derive(Debug, Clone, PartialEq)]
pub enum SectionProjection {
    /// Section resolved at this exact source.
    Resolved(SectionGeometry),
    /// Intent retains its references but has no successful geometry.
    Unresolved(UnresolvedReason),
}

/// One detail view's resolved geometry: the parent wireframe magnified into the region.
#[derive(Debug, Clone, PartialEq)]
pub struct DetailGeometry {
    /// Parent edges mapped into the detail's paper space, each clipped to the region and
    /// keeping the parent view's semantic feature addresses.
    pub edges: Vec<ProjectedEdge>,
    /// The mapped region centre in the detail's paper millimetres.
    pub region_center_mm: [f64; 2],
    /// The mapped region radius in the detail's paper millimetres.
    pub region_radius_mm: f64,
}

/// New verified detail geometry or the explicit unresolved state of the parent's body.
#[derive(Debug, Clone, PartialEq)]
pub enum DetailProjection {
    /// Detail resolved at this exact source.
    Resolved(DetailGeometry),
    /// Intent retains its references but has no successful geometry.
    Unresolved(UnresolvedReason),
}

/// Signed depth of a world point into a section's visible half-space: positive visible,
/// negative hidden, zero exactly on the cut plane. The plane-to-axis mapping lives in
/// [`Plane::depth_axis`] alone.
fn section_depth(section: &SectionSpec, point: [f64; 3]) -> f64 {
    let [x, y, z] = point;
    let depth = match section.plane.depth_axis() {
        0 => x,
        1 => y,
        _ => z,
    } - section.cut_mm;
    match section.side {
        CutSide::Positive => depth,
        CutSide::Negative => -depth,
    }
}

/// The world point at parameter `t` between two world points.
fn world_lerp([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3], t: f64) -> [f64; 3] {
    [ax + t * (bx - ax), ay + t * (by - ay), az + t * (bz - az)]
}

/// Deduplicates near-coincident contour points and orders a convex cut contour by angle
/// around its vertex centroid, deterministically. Fewer than three distinct points is a
/// degenerate sliver and carries no contour.
fn cut_contour(mut points: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    points.sort_by(|p, q| p[0].total_cmp(&q[0]).then(p[1].total_cmp(&q[1])));
    points.dedup_by(|b, a| (a[0] - b[0]).hypot(a[1] - b[1]) < ABSOLUTE_FLOOR_MM);
    if points.len() < 3 {
        return Vec::new();
    }
    let count = points.len() as f64;
    let (mut sx, mut sy) = (0.0, 0.0);
    for [x, y] in &points {
        sx += x;
        sy += y;
    }
    let (cx, cy) = (sx / count, sy / count);
    points.sort_by(|p, q| {
        let ap = (p[1] - cy).atan2(p[0] - cx);
        let aq = (q[1] - cy).atan2(q[0] - cx);
        ap.total_cmp(&aq)
            .then(p[0].total_cmp(&q[0]))
            .then(p[1].total_cmp(&q[1]))
    });
    points
}

/// One member's visible-half edges and cut-contour crossings under one section: the same
/// half-space clipping a single-member section applies, applied to one wireframe.
fn section_member(
    section: &SectionSpec,
    world: MemberEdges,
) -> Result<(Vec<ProjectedEdge>, Vec<[f64; 2]>), CommandError> {
    let mut edges = Vec::with_capacity(world.len());
    let mut crossings = Vec::new();
    for (id, ends) in world {
        let [a, b] = ends;
        let (da, db) = (section_depth(section, a), section_depth(section, b));
        // A strict sign change places the crossing point on the cut contour; an endpoint
        // exactly on the plane stays visible without adding a contour vertex.
        if da < 0.0 && db >= 0.0 || da >= 0.0 && db < 0.0 {
            // Both denominators are strictly nonzero by the strict sign change above.
            let t = da / (da - db);
            let crossing = world_lerp(a, b, t);
            crossings.push(paper_section(section, crossing)?);
        }
        let visible = |depth: f64| depth >= 0.0;
        if let Some((from, to)) = match (visible(da), visible(db)) {
            (true, true) => Some((a, b)),
            (false, false) => None,
            (true, false) => {
                let t = da / (da - db);
                Some((a, world_lerp(a, b, t)))
            }
            (false, true) => {
                let t = da / (da - db);
                Some((world_lerp(a, b, t), b))
            }
        } {
            edges.push(ProjectedEdge {
                feature: id,
                paper_mm: [paper_section(section, from)?, paper_section(section, to)?],
            });
        }
    }
    Ok((edges, crossings))
}

/// Resolves one section view of an admitted document from its exact pinned snapshot: the
/// visible half of the member wireframe and the exact cut contour. A section outside the
/// document refuses; a stale snapshot refuses before geometry; missing or unsupported
/// geometry is explicitly unresolved. All paper output is bounded.
pub fn resolve_section(
    drawing: &Drawing,
    section: &SectionSpec,
    snapshot: &ViewSnapshot,
) -> Result<SectionProjection, CommandError> {
    let spec = drawing.spec();
    check_pin(&spec.source, snapshot)?;
    if !spec.sections.contains(section) {
        return Err(failure(
            ErrorCode::InvalidArgument,
            "section does not belong to this document",
        ));
    }
    let world = match member_edges(spec.member, false, snapshot) {
        Ok(MemberWireframe::Box(edges) | MemberWireframe::Boundary(edges)) => edges,
        Err(reason) => return Ok(SectionProjection::Unresolved(reason)),
    };
    let (edges, crossings) = section_member(section, world)?;
    Ok(SectionProjection::Resolved(SectionGeometry {
        edges,
        cut_paper_mm: cut_contour(crossings),
    }))
}

/// Resolves every member of the document subject in one section view from the exact pinned
/// snapshot: one visible half and one cut contour per member — the same axis-aligned cut
/// applied to each member, in document order. A section outside the document refuses; a
/// stale snapshot refuses before geometry; a member that does not resolve leaves the whole
/// section explicitly unresolved, named with its element. All paper output is bounded.
pub fn resolve_members_section(
    drawing: &Drawing,
    section: &SectionSpec,
    snapshot: &ViewSnapshot,
) -> Result<MembersSectionProjection, CommandError> {
    let spec = drawing.spec();
    check_pin(&spec.source, snapshot)?;
    if !spec.sections.contains(section) {
        return Err(failure(
            ErrorCode::InvalidArgument,
            "section does not belong to this document",
        ));
    }
    let count = 1 + spec.subjects.len();
    let mut members = Vec::with_capacity(count);
    for element in document_members(drawing) {
        let world = match member_edges(element, element != spec.member, snapshot) {
            Ok(MemberWireframe::Box(edges) | MemberWireframe::Boundary(edges)) => edges,
            Err(reason) => {
                return Ok(MembersSectionProjection::Unresolved(AssemblyUnresolved {
                    element,
                    reason,
                }));
            }
        };
        let (edges, crossings) = section_member(section, world)?;
        members.push(MemberSection {
            element,
            edges,
            cut_paper_mm: cut_contour(crossings),
        });
    }
    Ok(MembersSectionProjection::Resolved(members))
}

/// Clips the paper segment `a`–`b` to the closed disk (centre, radius): the visible
/// sub-segment, or `None` when the segment stays outside. A zero-length segment is a point.
fn clip_disk_segment(
    a: [f64; 2],
    b: [f64; 2],
    centre: [f64; 2],
    radius: f64,
) -> Option<[[f64; 2]; 2]> {
    let [ax, ay] = a;
    let [bx, by] = b;
    let [cx, cy] = centre;
    let (dx, dy) = (bx - ax, by - ay);
    let (fx, fy) = (ax - cx, ay - cy);
    let q = dx * dx + dy * dy;
    if q <= 0.0 {
        // All inputs are bounded paper coordinates, so this cannot overflow.
        let inside = fx * fx + fy * fy <= radius * radius;
        let point = [ax, ay];
        return inside.then_some([point, point]);
    }
    let r = fx * dx + fy * dy;
    let disc = r * r - q * (fx * fx + fy * fy - radius * radius);
    if disc < 0.0 {
        return None;
    }
    let root = disc.sqrt();
    let t0 = ((-r - root) / q).max(0.0);
    let t1 = ((-r + root) / q).min(1.0);
    if t0 > t1 {
        return None;
    }
    Some([[ax + t0 * dx, ay + t0 * dy], [ax + t1 * dx, ay + t1 * dy]])
}

/// Resolves one detail view of an admitted document from its exact pinned snapshot: the
/// parent view's wireframe magnified by the two scales' ratio around the region centre and
/// clipped to the region. A detail outside the document refuses; a stale snapshot refuses
/// before geometry; the parent's explicit unresolved state is the detail's.
pub fn resolve_detail(
    drawing: &Drawing,
    detail: &DetailSpec,
    snapshot: &ViewSnapshot,
) -> Result<DetailProjection, CommandError> {
    let spec = drawing.spec();
    check_pin(&spec.source, snapshot)?;
    if !spec.details.contains(detail) {
        return Err(failure(
            ErrorCode::InvalidArgument,
            "detail does not belong to this document",
        ));
    }
    // Admission guarantees the parent is the primary view or a placed view.
    let parent = if detail.parent == spec.view.id {
        &spec.view
    } else {
        spec.views
            .iter()
            .find(|placed| placed.id == detail.parent)
            .ok_or_else(|| {
                failure(
                    ErrorCode::InvalidArgument,
                    "detail parent is not a view of this document",
                )
            })?
    };
    let magnification = parent.scale_denominator / detail.scale_denominator;
    let (centre, radius, origin) = (
        detail.center_paper_mm,
        detail.radius_mm,
        detail.paper_origin_mm,
    );
    let map = |[x, y]: [f64; 2]| {
        bounded([
            (x - centre[0]) * magnification + origin[0],
            (y - centre[1]) * magnification + origin[1],
        ])
    };
    let edges = match body_edges(parent, spec.member, snapshot)? {
        BodyProjection::Resolved(edges) => edges,
        BodyProjection::Unresolved(reason) => return Ok(DetailProjection::Unresolved(reason)),
    };
    let mut mapped = Vec::with_capacity(edges.len());
    for edge in edges {
        let ProjectedEdge {
            feature,
            paper_mm: [a, b],
        } = edge;
        if let Some([from, to]) = clip_disk_segment(a, b, centre, radius) {
            mapped.push(ProjectedEdge {
                feature,
                paper_mm: [map(from)?, map(to)?],
            });
        }
    }
    Ok(DetailProjection::Resolved(DetailGeometry {
        edges: mapped,
        region_center_mm: bounded(origin)?,
        region_radius_mm: radius * magnification,
    }))
}

/// Resolves every member of the document subject in one detail view from the exact pinned
/// snapshot: the parent view's per-member wireframes mapped by the two scales' ratio and
/// clipped to the region, each keeping the parent view's semantic feature addresses. A
/// detail outside the document refuses; a stale snapshot refuses before geometry; the
/// parent's explicit unresolved state for any member is the detail's, named with its
/// element. All paper output is bounded.
pub fn resolve_members_detail(
    drawing: &Drawing,
    detail: &DetailSpec,
    snapshot: &ViewSnapshot,
) -> Result<MembersDetailProjection, CommandError> {
    let spec = drawing.spec();
    check_pin(&spec.source, snapshot)?;
    if !spec.details.contains(detail) {
        return Err(failure(
            ErrorCode::InvalidArgument,
            "detail does not belong to this document",
        ));
    }
    // Admission guarantees the parent is the primary view or a placed view.
    let parent = if detail.parent == spec.view.id {
        &spec.view
    } else {
        spec.views
            .iter()
            .find(|placed| placed.id == detail.parent)
            .ok_or_else(|| {
                failure(
                    ErrorCode::InvalidArgument,
                    "detail parent is not a view of this document",
                )
            })?
    };
    let magnification = parent.scale_denominator / detail.scale_denominator;
    let (centre, radius, origin) = (
        detail.center_paper_mm,
        detail.radius_mm,
        detail.paper_origin_mm,
    );
    let map = |[x, y]: [f64; 2]| {
        bounded([
            (x - centre[0]) * magnification + origin[0],
            (y - centre[1]) * magnification + origin[1],
        ])
    };
    let count = 1 + spec.subjects.len();
    let mut members = Vec::with_capacity(count);
    for element in document_members(drawing) {
        let edges = match member_projection(parent, element, element != spec.member, snapshot)? {
            Ok(edges) => edges,
            Err(reason) => {
                return Ok(MembersDetailProjection::Unresolved(AssemblyUnresolved {
                    element,
                    reason,
                }));
            }
        };
        let mut mapped = Vec::with_capacity(edges.len());
        for edge in edges {
            let ProjectedEdge {
                feature,
                paper_mm: [a, b],
            } = edge;
            if let Some([from, to]) = clip_disk_segment(a, b, centre, radius) {
                mapped.push(ProjectedEdge {
                    feature,
                    paper_mm: [map(from)?, map(to)?],
                });
            }
        }
        members.push(MemberBody {
            element,
            edges: mapped,
        });
    }
    Ok(MembersDetailProjection::Resolved(MembersDetailGeometry {
        members,
        region_center_mm: bounded(origin)?,
        region_radius_mm: radius * magnification,
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::drawing::{
        DEFAULT_SCALE_DENOMINATOR, DimensionSpec, DrawingSpec, SourceModelPin, ViewSpec,
    };
    use crate::element::ElementKind;
    use crate::scene::SceneMesh;
    use crate::{Limits, ViewPin, ViewSnapshot};
    use beamcraft_geom::{Point3, Translation3};
    use beamcraft_kernel::ops::{Body, CutPlane, Keep, plane_cut};
    use beamcraft_kernel::{RectangularPlate, rectangular_plate};
    use beamcraft_model::digest::{ContentDigest, Sha256};
    use beamcraft_model::id::{
        DimensionId, DrawingId, DrawingViewId, ElementId, ProjectId, RevisionId,
    };

    const A: &str = "01900000-0000-7000-8000-000000000001";
    const B: &str = "01900000-0000-7000-8000-000000000002";
    const C: &str = "01900000-0000-7000-8000-000000000003";
    const MEMBER: &str = "019a7bf0-0000-7000-8000-000000700002";
    const SUBJECT: &str = "019a7bf0-0000-7000-8000-000000700003";
    const PLATE_ELEMENT: &str = "019a7bf0-0000-7000-8000-000000700004";
    const ABSENT: &str = "019a7bf0-0000-7000-8000-000000700005";
    const ASSEMBLY_ELEMENT: &str = "019a7bf0-0000-7000-8000-000000700006";
    const SECTION: &str = "01900000-0000-7000-8000-000000000341";
    const DETAIL: &str = "01900000-0000-7000-8000-000000000342";

    /// One straight member's uncut box mesh, built from the real kernel.
    fn member_mesh() -> SceneMesh {
        let plate = rectangular_plate(RectangularPlate {
            width_mm: 3000.0,
            length_mm: 200.0,
            thickness_mm: 300.0,
        })
        .expect("plate body");
        let body = Body::from_plate(&plate).expect("kernel body");
        let blob: Vec<u8> = body.to_blob();
        let digest = Sha256::digest(&blob).expect("mesh digest");
        let count =
            u32::from_le_bytes(blob.get(12..16).expect("header").try_into().expect("count"));
        let vertices = (0..count)
            .map(|i| {
                let at = 32 + i as usize * 24;
                let mut p = [0.0; 3];
                for (axis, value) in p.iter_mut().enumerate() {
                    let bytes = blob
                        .get(at + axis * 8..at + axis * 8 + 8)
                        .expect("position");
                    *value = f64::from_le_bytes(bytes.try_into().expect("f64"));
                }
                Point3::new(p[0], p[1], p[2])
            })
            .collect();
        SceneMesh::new(blob, digest, vertices)
    }

    /// Two straight members at separate world positions (both keep canonical box topology),
    /// one plate element beside them and one body-less assembly element for the
    /// unsupported-subject refusal.
    fn assembly_snapshot() -> (Drawing, ViewSnapshot) {
        let member = ElementId::parse(MEMBER).unwrap();
        let subject = ElementId::parse(SUBJECT).unwrap();
        let plate_element = ElementId::parse(PLATE_ELEMENT).unwrap();
        let assembly_element = ElementId::parse(ASSEMBLY_ELEMENT).unwrap();
        let scene = vec![
            crate::scene::SceneElement::new(
                member,
                ElementKind::Beam,
                Translation3::new(0.0, 0.0, 0.0).expect("placement"),
                member_mesh(),
            ),
            crate::scene::SceneElement::new(
                subject,
                ElementKind::Beam,
                Translation3::new(5000.0, 0.0, 0.0).expect("placement"),
                member_mesh(),
            ),
            crate::scene::SceneElement::new(
                plate_element,
                ElementKind::Plate,
                Translation3::new(10_000.0, 0.0, 0.0).expect("placement"),
                member_mesh(),
            ),
            crate::scene::SceneElement::new(
                assembly_element,
                ElementKind::Assembly,
                Translation3::new(20_000.0, 0.0, 0.0).expect("placement"),
                member_mesh(),
            ),
        ];
        admitted(scene, vec![subject])
    }

    /// Admits the assembly document over `scene` with the given subjects and pins the
    /// snapshot to it.
    fn admitted(
        scene: Vec<crate::scene::SceneElement>,
        subjects: Vec<ElementId>,
    ) -> (Drawing, ViewSnapshot) {
        let drawing = Drawing::admit(DrawingSpec {
            id: DrawingId::parse(A).unwrap(),
            name: "Assembly".to_owned(),
            source: SourceModelPin {
                project: ProjectId::parse(A).unwrap(),
                revision: RevisionId::parse(B).unwrap(),
                manifest: ContentDigest::from_bytes([1; 32]),
                schema: ContentDigest::from_bytes([2; 32]),
                generation: 42,
            },
            member: ElementId::parse(MEMBER).unwrap(),
            subjects,
            view: ViewSpec {
                id: DrawingViewId::parse(B).unwrap(),
                plane: Plane::Front,
                scale_denominator: DEFAULT_SCALE_DENOMINATOR,
                paper_origin_mm: [0.0, 0.0],
                title: None,
            },
            dimension: DimensionSpec {
                id: DimensionId::parse(C).unwrap(),
                anchors: ["v.x0.y0.z0", "v.x0.y0.z1"]
                    .map(|role| FeatureId::parse(&format!("fid1:{MEMBER}:member:{role}")).unwrap()),
                paper_offset_mm: 10.0,
                decimal_places: 0,
            },
            drafting: Vec::new(),
            layers: Vec::new(),
            views: Vec::new(),
            sections: Vec::new(),
            details: Vec::new(),
            sheet: None,
        })
        .unwrap();
        let pin = drawing.spec().source;
        let snapshot = ViewSnapshot::build(
            ViewPin::new(pin.manifest, pin.generation),
            scene,
            &Limits::default(),
        )
        .unwrap();
        (drawing, snapshot)
    }

    /// The paper bounds of one resolved member body.
    fn body_bounds(body: &MemberBody) -> ([f64; 2], [f64; 2]) {
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for edge in &body.edges {
            for [x, y] in edge.paper_mm {
                low[0] = low[0].min(x);
                low[1] = low[1].min(y);
                high[0] = high[0].max(x);
                high[1] = high[1].max(y);
            }
        }
        (low, high)
    }

    /// Whether an edge of the body crosses its paper bounds at `x`, strictly inside them:
    /// a hole wall seen across the plate's thickness.
    fn crosses_at(body: &MemberBody, x: f64) -> bool {
        let (low, high) = body_bounds(body);
        body.edges.iter().any(|edge| {
            edge.paper_mm
                .iter()
                .all(|[px, _]| *px > low[0] + 0.01 && *px < high[0] - 0.01 && (px - x).abs() < 0.02)
        })
    }

    /// Whether whole edges form the four sides of the body's paper bounds.
    fn outline_is_complete(body: &MemberBody) -> bool {
        let ([lx, ly], [hx, hy]) = body_bounds(body);
        let near =
            |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9;
        [
            [[lx, ly], [hx, ly]],
            [[hx, ly], [hx, hy]],
            [[hx, hy], [lx, hy]],
            [[lx, hy], [lx, ly]],
        ]
        .into_iter()
        .all(|[from, to]| {
            body.edges.iter().any(|edge| {
                let [a, b] = edge.paper_mm;
                (near(a, from) && near(b, to)) || (near(a, to) && near(b, from))
            })
        })
    }

    #[test]
    fn an_assembly_view_resolves_every_member_and_the_single_member_contract_stays_frozen() {
        let (drawing, snapshot) = assembly_snapshot();
        let view = drawing.spec().view.clone();
        let members = resolve_members(&drawing, &view, &snapshot).unwrap();
        let MembersProjection::Resolved(bodies) = members else {
            panic!("both members resolve");
        };
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0].element, drawing.spec().member);
        assert_eq!(bodies[1].element, drawing.spec().subjects[0]);
        for body in &bodies {
            assert_eq!(body.edges.len(), 12);
            for edge in &body.edges {
                assert_eq!(edge.feature.element(), body.element);
            }
        }
        // The subject sits beside the primary member on the paper, not on top of it.
        let (_, high_primary) = body_bounds(&bodies[0]);
        let (low_subject, _) = body_bounds(&bodies[1]);
        assert!(high_primary[0] < low_subject[0]);

        // An empty subject resolves the primary member's edges exactly as the frozen
        // single-member path did: byte-compatible output, edge for edge.
        let mut single = drawing.spec().clone();
        single.subjects = Vec::new();
        let single = Drawing::admit(single).unwrap();
        let single_members = resolve_members(&single, &view, &snapshot).unwrap();
        let MembersProjection::Resolved(single_bodies) = single_members else {
            panic!("the single member resolves");
        };
        let flat: Vec<ProjectedEdge> = single_bodies
            .iter()
            .flat_map(|body| body.edges.iter().cloned())
            .collect();
        match resolve(&single, &snapshot).unwrap().body {
            BodyProjection::Resolved(edges) => assert_eq!(edges, flat),
            BodyProjection::Unresolved(reason) => panic!("unexpected unresolved: {reason:?}"),
        }
    }

    #[test]
    fn an_unresolvable_subject_leaves_the_whole_view_explicitly_unresolved() {
        // A subject absent from the pinned source is missing_owner, named with its element.
        let (drawing, snapshot) = assembly_snapshot();
        let mut spec = drawing.spec().clone();
        spec.subjects.push(ElementId::parse(ABSENT).unwrap());
        let drawing = Drawing::admit(spec).unwrap();
        let view = drawing.spec().view.clone();
        let members = resolve_members(&drawing, &view, &snapshot).unwrap();
        let MembersProjection::Unresolved(unresolved) = members else {
            panic!("the absent subject leaves the view unresolved");
        };
        assert_eq!(unresolved.element.to_string(), ABSENT);
        assert_eq!(unresolved.reason, UnresolvedReason::MissingOwner);

        // A subject without a body is unsupported_body, and the primary resolution shares
        // the reason across body and dimension: no partial assembly is ever reported resolved.
        let (drawing, snapshot) = assembly_snapshot();
        let mut spec = drawing.spec().clone();
        spec.subjects
            .push(ElementId::parse(ASSEMBLY_ELEMENT).unwrap());
        let drawing = Drawing::admit(spec).unwrap();
        let view = drawing.spec().view.clone();
        let members = resolve_members(&drawing, &view, &snapshot).unwrap();
        let MembersProjection::Unresolved(unresolved) = members else {
            panic!("the assembly subject leaves the view unresolved");
        };
        assert_eq!(unresolved.element.to_string(), ASSEMBLY_ELEMENT);
        assert_eq!(unresolved.reason, UnresolvedReason::UnsupportedBody);
        let projection = resolve(&drawing, &snapshot).unwrap();
        assert!(matches!(
            projection.body,
            BodyProjection::Unresolved(UnresolvedReason::UnsupportedBody)
        ));
        assert!(matches!(
            projection.dimension,
            DimensionProjection::Unresolved(UnresolvedReason::UnsupportedBody)
        ));
    }

    #[test]
    fn a_plate_subject_draws_beside_the_members_and_never_takes_the_primary_place() {
        // Fork issue 946: a joint's end plate is an assembly subject. It draws its own named
        // edges under its own identity, after the members, in document order.
        let (drawing, snapshot) = assembly_snapshot();
        let mut spec = drawing.spec().clone();
        spec.subjects.push(ElementId::parse(PLATE_ELEMENT).unwrap());
        let drawing = Drawing::admit(spec).unwrap();
        let view = drawing.spec().view.clone();
        let members = resolve_members(&drawing, &view, &snapshot).unwrap();
        let MembersProjection::Resolved(bodies) = members else {
            panic!("the plate subject resolves");
        };
        assert_eq!(bodies.len(), 3);
        let plate = &bodies[2];
        assert_eq!(plate.element.to_string(), PLATE_ELEMENT);
        assert_eq!(plate.edges.len(), 12);
        for edge in &plate.edges {
            assert_eq!(edge.feature.element(), plate.element);
            assert_eq!(edge.feature.body(), BodyKind::Plate);
        }
        // The plate sits beside the members on the paper, not on top of them.
        let (_, high_subject) = body_bounds(&bodies[1]);
        let (low_plate, _) = body_bounds(plate);
        assert!(high_subject[0] < low_plate[0]);

        // The primary place stays a member's: the document's dimension binds the selected
        // member's vertices, so a plate selected as that member is still unsupported.
        let mut spec = drawing.spec().clone();
        spec.member = plate.element;
        spec.subjects = vec![ElementId::parse(SUBJECT).unwrap()];
        spec.dimension.anchors = ["v.x0.y0.z0", "v.x0.y0.z1"]
            .map(|role| FeatureId::parse(&format!("fid1:{PLATE_ELEMENT}:member:{role}")).unwrap());
        let drawing = Drawing::admit(spec).unwrap();
        let members = resolve_members(&drawing, &view, &snapshot).unwrap();
        let MembersProjection::Unresolved(unresolved) = members else {
            panic!("a plate primary leaves the view unresolved");
        };
        assert_eq!(unresolved.element.to_string(), PLATE_ELEMENT);
        assert_eq!(unresolved.reason, UnresolvedReason::UnsupportedBody);
    }

    /// A 300 × 200 × 12 plate with one sixteen-point through hole of radius 9 per centre,
    /// cut by the real kernel, as a scene mesh that carries the last operation's face table.
    fn holed_plate_mesh(centres: &[f64]) -> SceneMesh {
        use beamcraft_kernel::ops::{HoleCutter, through_hole};
        use beamcraft_kernel::profile::{Cavity, Point2};
        let plate = rectangular_plate(RectangularPlate {
            width_mm: 300.0,
            length_mm: 200.0,
            thickness_mm: 12.0,
        })
        .expect("plate body");
        let mut body = Body::from_plate(&plate).expect("kernel body");
        let mut holed = None;
        for (ordinal, cx) in centres.iter().enumerate() {
            let cavity = Cavity::polygon(
                (0..16)
                    .map(|i| {
                        let angle = -std::f64::consts::TAU * i as f64 / 16.0;
                        Point2::new(cx + 9.0 * angle.cos(), 100.0 + 9.0 * angle.sin())
                    })
                    .collect(),
            );
            let result = through_hole(&body, &HoleCutter::new(cavity, -1.0, 13.0, ordinal as u16))
                .expect("hole");
            body = result.body().clone();
            holed = Some(result);
        }
        let holed = holed.expect("a hole");
        let blob: Vec<u8> = holed.body().to_blob();
        let digest = Sha256::digest(&blob).expect("mesh digest");
        let count =
            u32::from_le_bytes(blob.get(12..16).expect("header").try_into().expect("count"));
        let vertices = (0..count)
            .map(|i| {
                let at = 32 + i as usize * 24;
                let mut p = [0.0; 3];
                for (axis, value) in p.iter_mut().enumerate() {
                    let bytes = blob
                        .get(at + axis * 8..at + axis * 8 + 8)
                        .expect("position");
                    *value = f64::from_le_bytes(bytes.try_into().expect("f64"));
                }
                Point3::new(p[0], p[1], p[2])
            })
            .collect();
        SceneMesh::new(blob, digest, vertices).with_face_table(holed.face_table().to_vec())
    }

    #[test]
    fn a_holed_plate_subject_draws_its_outline_and_holes() {
        let plate_element = ElementId::parse(PLATE_ELEMENT).unwrap();
        let document = |mesh| {
            let scene = vec![
                crate::scene::SceneElement::new(
                    ElementId::parse(MEMBER).unwrap(),
                    ElementKind::Beam,
                    Translation3::new(0.0, 0.0, 0.0).expect("placement"),
                    member_mesh(),
                ),
                crate::scene::SceneElement::new(
                    plate_element,
                    ElementKind::Plate,
                    Translation3::new(5000.0, 0.0, 0.0).expect("placement"),
                    mesh,
                ),
            ];
            let (drawing, snapshot) = admitted(scene, vec![plate_element]);
            let view = drawing.spec().view.clone();
            let MembersProjection::Resolved(bodies) =
                resolve_members(&drawing, &view, &snapshot).unwrap()
            else {
                panic!("the plate subject resolves");
            };
            assert_eq!(bodies.len(), 2);
            let plate = bodies.into_iter().nth(1).expect("the plate body");
            if plate
                .edges
                .iter()
                .any(|e| e.feature.kind() == FeatureKind::Edge)
            {
                // Independently resolve every named edge using the public single-feature
                // API. The batched projection must retain order and coincident strokes.
                let expected: Vec<_> = list_features(&snapshot, &plate_element)
                    .unwrap()
                    .into_iter()
                    .filter(|id| id.kind() == FeatureKind::Edge)
                    .map(|feature| {
                        let found = lookup_feature(&snapshot, &feature.to_string()).unwrap();
                        let FeatureGeometry::Edge { ends, .. } = found.world else {
                            panic!("edge geometry expected");
                        };
                        ProjectedEdge {
                            feature,
                            paper_mm: ends.map(|p| paper(&view, p).unwrap()),
                        }
                    })
                    .collect();
                assert_eq!(plate.edges, expected);
            }
            plate
        };

        // One hole: measured 56 boundary edges, inside the 64-edge boundary budget, so the
        // hole draws through the evaluated boundary of the plate's named faces.
        let plate = document(holed_plate_mesh(&[75.0]));
        assert_eq!(plate.element, plate_element);
        assert!(
            plate
                .edges
                .iter()
                .all(|edge| edge.feature.kind() == FeatureKind::Face)
        );
        assert!(
            crosses_at(&plate, 50.75),
            "the hole walls draw inside the plate outline"
        );
        assert!(outline_is_complete(&plate), "the plate outline is complete");
        for edge in &plate.edges {
            assert_eq!(edge.feature.element(), plate_element);
        }

        // Two holes: measured 108 named edges, over the budget, so the plate keeps the named
        // edge wireframe of any over-budget body, frozen role order and coincident edges
        // retained. Its outline and both holes still draw, under their own edge addresses.
        let plate = document(holed_plate_mesh(&[75.0, 225.0]));
        assert!(
            plate
                .edges
                .iter()
                .all(|edge| edge.feature.kind() == FeatureKind::Edge)
        );
        assert!(crosses_at(&plate, 50.75), "the first hole draws");
        assert!(crosses_at(&plate, 52.25), "the second hole draws");
        assert!(outline_is_complete(&plate), "the plate outline is complete");
        for edge in &plate.edges {
            assert_eq!(edge.feature.element(), plate_element);
        }
    }

    /// The lower and upper corners of a set of paper points.
    fn extents(points: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
        let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for [x, y] in points {
            low[0] = low[0].min(*x);
            low[1] = low[1].min(*y);
            high[0] = high[0].max(*x);
            high[1] = high[1].max(*y);
        }
        (low, high)
    }

    #[test]
    fn a_section_through_the_plate_cuts_it_with_its_own_contour() {
        // The plane at x = 11500 crosses the plate (x 10000..13000) and leaves the member and
        // the other subject on its hidden side. Only the plate keeps a visible half, and its
        // cut contour is exactly the plate's 200 x 300 section, 2 x 3 mm on paper at 1:100.
        let (drawing, snapshot) = assembly_snapshot();
        let section = SectionSpec {
            id: DrawingViewId::parse(SECTION).unwrap(),
            plane: Plane::Right,
            cut_mm: 11_500.0,
            side: CutSide::Positive,
            scale_denominator: DEFAULT_SCALE_DENOMINATOR,
            paper_origin_mm: [60.0, 140.0],
            title: None,
        };
        let mut spec = drawing.spec().clone();
        spec.subjects.push(ElementId::parse(PLATE_ELEMENT).unwrap());
        spec.sections = vec![section.clone()];
        let drawing = Drawing::admit(spec).unwrap();
        let members = resolve_members_section(&drawing, &section, &snapshot).unwrap();
        let MembersSectionProjection::Resolved(bodies) = members else {
            panic!("the plate cuts");
        };
        assert_eq!(bodies.len(), 3);
        for hidden in &bodies[..2] {
            assert!(hidden.edges.is_empty());
            assert!(hidden.cut_paper_mm.is_empty());
        }
        let plate = &bodies[2];
        assert_eq!(plate.element.to_string(), PLATE_ELEMENT);
        assert!(!plate.edges.is_empty());
        assert_eq!(plate.cut_paper_mm.len(), 4, "{:?}", plate.cut_paper_mm);
        assert_eq!(extents(&plate.cut_paper_mm).0, [60.0, 140.0]);
        assert_eq!(extents(&plate.cut_paper_mm).1, [62.0, 143.0]);
        for edge in &plate.edges {
            assert_eq!(edge.feature.element(), plate.element);
        }

        // Seen from the other side, the same plane cuts the plate again with the same
        // contour, and the member is whole beside it.
        let mut spec = drawing.spec().clone();
        let flipped = SectionSpec {
            side: CutSide::Negative,
            ..section.clone()
        };
        spec.sections = vec![flipped.clone()];
        let drawing = Drawing::admit(spec).unwrap();
        let members = resolve_members_section(&drawing, &flipped, &snapshot).unwrap();
        let MembersSectionProjection::Resolved(bodies) = members else {
            panic!("the other side resolves");
        };
        assert!(!bodies[0].edges.is_empty());
        assert!(bodies[0].cut_paper_mm.is_empty());
        assert!(!bodies[2].edges.is_empty());
        assert_eq!(
            bodies[2].cut_paper_mm.len(),
            4,
            "{:?}",
            bodies[2].cut_paper_mm
        );
        assert_eq!(extents(&bodies[2].cut_paper_mm).0, [60.0, 140.0]);
        assert_eq!(extents(&bodies[2].cut_paper_mm).1, [62.0, 143.0]);
    }

    #[test]
    fn a_detail_over_the_plate_shows_its_clipped_edges_under_their_identity() {
        // The detail's circle (centre x 101, radius 2 mm) covers the plate's left side in the
        // front view (paper x 100..130, y 0..3). That side lies whole inside the circle, the
        // top and bottom edges leave it, and every mapped edge stays the plate's own.
        let (drawing, snapshot) = assembly_snapshot();
        let detail = DetailSpec {
            id: DrawingViewId::parse(DETAIL).unwrap(),
            parent: drawing.spec().view.id,
            center_paper_mm: [101.0, 1.5],
            radius_mm: 2.0,
            scale_denominator: 20.0,
            paper_origin_mm: [120.0, 140.0],
            title: None,
        };
        let mut spec = drawing.spec().clone();
        spec.subjects.push(ElementId::parse(PLATE_ELEMENT).unwrap());
        spec.details = vec![detail.clone()];
        let drawing = Drawing::admit(spec).unwrap();
        let members = resolve_members_detail(&drawing, &detail, &snapshot).unwrap();
        let MembersDetailProjection::Resolved(geometry) = members else {
            panic!("the detail over the plate resolves");
        };
        let plate = &geometry.members[2];
        assert_eq!(plate.element.to_string(), PLATE_ELEMENT);
        assert!(!plate.edges.is_empty());
        // Magnified five times: the plate's 3 mm side is 15 mm, the region a 10 mm circle.
        assert!((geometry.region_radius_mm - 10.0).abs() < 1e-9);
        let [origin_x, origin_y] = detail.paper_origin_mm;
        let mut lengths = Vec::new();
        for edge in &plate.edges {
            assert_eq!(edge.feature.element(), plate.element);
            for point in edge.paper_mm {
                assert!(
                    (point[0] - origin_x).hypot(point[1] - origin_y)
                        <= geometry.region_radius_mm + 1e-9
                );
            }
            let [[ax, ay], [bx, by]] = edge.paper_mm;
            lengths.push((ax - bx).hypot(ay - by));
        }
        assert!(
            lengths.iter().any(|length| (length - 15.0).abs() < 1e-9),
            "a whole side of the plate: {lengths:?}"
        );
        assert!(
            lengths
                .iter()
                .any(|length| *length > 0.0 && *length < 15.0 - 1e-3),
            "an edge clipped by the detail's circle: {lengths:?}"
        );
    }

    #[test]
    fn a_snapshot_of_another_source_refuses_before_any_geometry() {
        let (drawing, snapshot) = assembly_snapshot();
        let view = drawing.spec().view.clone();
        let section = SectionSpec {
            id: DrawingViewId::parse(SECTION).unwrap(),
            plane: Plane::Right,
            cut_mm: 2500.0,
            side: CutSide::Positive,
            scale_denominator: DEFAULT_SCALE_DENOMINATOR,
            paper_origin_mm: [60.0, 140.0],
            title: None,
        };
        let detail = DetailSpec {
            id: DrawingViewId::parse(DETAIL).unwrap(),
            parent: drawing.spec().view.id,
            center_paper_mm: [40.0, 1.5],
            radius_mm: 60.0,
            scale_denominator: 20.0,
            paper_origin_mm: [120.0, 140.0],
            title: None,
        };
        let mut spec = drawing.spec().clone();
        spec.sections = vec![section.clone()];
        spec.details = vec![detail.clone()];
        let drawing = Drawing::admit(spec).unwrap();
        // The control: the same drawing resolves against the snapshot of its own pin.
        assert!(resolve(&drawing, &snapshot).is_ok());

        // Another generation of the same manifest, and another manifest of the same
        // generation. The pin is checked before any geometry: even a snapshot without the
        // elements refuses as stale instead of resolving them as missing.
        let pin = drawing.spec().source;
        let next_generation = ViewSnapshot::build(
            ViewPin::new(pin.manifest, pin.generation + 1),
            Vec::new(),
            &Limits::default(),
        )
        .unwrap();
        let other_manifest = ViewSnapshot::build(
            ViewPin::new(ContentDigest::from_bytes([9; 32]), pin.generation),
            Vec::new(),
            &Limits::default(),
        )
        .unwrap();
        for stale in [&next_generation, &other_manifest] {
            for refusal in [
                resolve(&drawing, stale).map(|_| ()),
                resolve_primary(&drawing, stale).map(|_| ()),
                resolve_view(&drawing, &view, stale).map(|_| ()),
                resolve_members(&drawing, &view, stale).map(|_| ()),
                resolve_section(&drawing, &section, stale).map(|_| ()),
                resolve_members_section(&drawing, &section, stale).map(|_| ()),
                resolve_detail(&drawing, &detail, stale).map(|_| ()),
                resolve_members_detail(&drawing, &detail, stale).map(|_| ()),
            ] {
                assert_eq!(refusal.unwrap_err().code, ErrorCode::StaleWorkspace);
            }
        }
    }

    #[test]
    fn an_assembly_section_cuts_every_member_with_its_own_contour() {
        let (drawing, snapshot) = assembly_snapshot();
        let section = SectionSpec {
            id: DrawingViewId::parse(SECTION).unwrap(),
            plane: Plane::Right,
            cut_mm: 2500.0,
            side: CutSide::Positive,
            scale_denominator: DEFAULT_SCALE_DENOMINATOR,
            paper_origin_mm: [60.0, 140.0],
            title: None,
        };
        let mut spec = drawing.spec().clone();
        spec.subjects.push(ElementId::parse(PLATE_ELEMENT).unwrap());
        spec.sections = vec![section.clone()];
        let drawing = Drawing::admit(spec).unwrap();
        let members = resolve_members_section(&drawing, &section, &snapshot).unwrap();
        let MembersSectionProjection::Resolved(bodies) = members else {
            panic!("both members and the plate cut");
        };
        assert_eq!(bodies.len(), 3);
        assert_eq!(bodies[0].element, drawing.spec().member);
        assert_eq!(bodies[1].element, drawing.spec().subjects[0]);
        // The cut crosses the primary member: it keeps its visible half and its own contour.
        assert!(bodies[0].cut_paper_mm.len() >= 3);
        assert!(!bodies[0].edges.is_empty());
        // The cut plane stops before the subject and the plate: both stay whole, no contour.
        assert!(bodies[1].cut_paper_mm.is_empty());
        assert!(!bodies[1].edges.is_empty());
        assert_eq!(bodies[2].element.to_string(), PLATE_ELEMENT);
        assert!(bodies[2].cut_paper_mm.is_empty());
        assert!(!bodies[2].edges.is_empty());
        for member in &bodies {
            for edge in &member.edges {
                assert_eq!(edge.feature.element(), member.element);
            }
        }
    }

    #[test]
    fn an_assembly_detail_magnifies_every_member_of_its_parent() {
        let (drawing, snapshot) = assembly_snapshot();
        let detail = DetailSpec {
            id: DrawingViewId::parse(DETAIL).unwrap(),
            parent: drawing.spec().view.id,
            center_paper_mm: [40.0, 1.5],
            radius_mm: 60.0,
            scale_denominator: 20.0,
            paper_origin_mm: [120.0, 140.0],
            title: None,
        };
        let mut spec = drawing.spec().clone();
        spec.subjects.push(ElementId::parse(PLATE_ELEMENT).unwrap());
        spec.details = vec![detail.clone()];
        let drawing = Drawing::admit(spec).unwrap();
        let members = resolve_members_detail(&drawing, &detail, &snapshot).unwrap();
        let MembersDetailProjection::Resolved(geometry) = members else {
            panic!("both members and the plate magnify");
        };
        assert_eq!(geometry.members.len(), 3);
        assert_eq!(geometry.members[0].element, drawing.spec().member);
        assert_eq!(geometry.members[1].element, drawing.spec().subjects[0]);
        // The plate keeps its place in document order; it lies outside this detail's region.
        assert_eq!(geometry.members[2].element.to_string(), PLATE_ELEMENT);
        assert!(geometry.region_radius_mm > 0.0);
        for member in &geometry.members[..2] {
            assert!(!member.edges.is_empty());
            for edge in &member.edges {
                assert_eq!(edge.feature.element(), member.element);
            }
        }
        // The subject magnifies beside the primary, at the detail's own scale.
        let (_, high_primary) = body_bounds(&geometry.members[0]);
        let (low_subject, _) = body_bounds(&geometry.members[1]);
        assert!(high_primary[0] < low_subject[0]);
    }

    /// A cut member snapshot built with the real kernel: the R200x300 beam box cut by the
    /// visual audit's oblique plane, keeping the negative half.
    fn cut_member_snapshot() -> (Drawing, ViewSnapshot) {
        let plate = rectangular_plate(RectangularPlate {
            width_mm: 3000.0,
            length_mm: 200.0,
            thickness_mm: 300.0,
        })
        .expect("plate body");
        let body = Body::from_plate(&plate).expect("kernel body");
        // The plane goes at the audit's relative position (two thirds along the axis),
        // placed inside the body's own local extent whatever convention the builder uses.
        let base_blob = body.to_blob();
        let count = u32::from_le_bytes(
            base_blob
                .get(12..16)
                .expect("header")
                .try_into()
                .expect("count"),
        );
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for i in 0..count {
            let at = 32 + i as usize * 24;
            for (axis, value) in low.iter_mut().zip(high.iter_mut()).enumerate() {
                let bytes = base_blob
                    .get(at + axis * 8..at + axis * 8 + 8)
                    .expect("position");
                let v = f64::from_le_bytes(bytes.try_into().expect("f64"));
                *value.0 = value.0.min(v);
                *value.1 = value.1.max(v);
            }
        }
        let point = [
            low[0] + (high[0] - low[0]) * 2.0 / 3.0,
            0.0,
            (low[2] + high[2]) / 2.0,
        ];
        let cut = plane_cut(
            &body,
            &CutPlane::new(point, [1.0, 0.0, 0.5]),
            Keep::Negative,
            0,
        )
        .expect("oblique cut");
        let blob: Vec<u8> = cut.body().to_blob();
        let digest = Sha256::digest(&blob).expect("mesh digest");
        let count =
            u32::from_le_bytes(blob.get(12..16).expect("header").try_into().expect("count"));
        let vertices = (0..count)
            .map(|i| {
                let at = 32 + i as usize * 24;
                let mut p = [0.0; 3];
                for (axis, value) in p.iter_mut().enumerate() {
                    let bytes = blob
                        .get(at + axis * 8..at + axis * 8 + 8)
                        .expect("position");
                    *value = f64::from_le_bytes(bytes.try_into().expect("f64"));
                }
                Point3::new(p[0], p[1], p[2])
            })
            .collect();
        let member = ElementId::parse(MEMBER).unwrap();
        let mesh =
            SceneMesh::new(blob, digest, vertices).with_face_table(cut.face_table().to_vec());
        let placement = Translation3::new(0.0, 0.0, 0.0).expect("placement");
        let scene = vec![crate::scene::SceneElement::new(
            member,
            ElementKind::Beam,
            placement,
            mesh,
        )];
        let drawing = Drawing::admit(DrawingSpec {
            id: DrawingId::parse(A).unwrap(),
            name: "Cut member".to_owned(),
            source: SourceModelPin {
                project: ProjectId::parse(A).unwrap(),
                revision: RevisionId::parse(B).unwrap(),
                manifest: ContentDigest::from_bytes([1; 32]),
                schema: ContentDigest::from_bytes([2; 32]),
                generation: 42,
            },
            member,
            subjects: Vec::new(),
            view: ViewSpec {
                id: DrawingViewId::parse(B).unwrap(),
                plane: Plane::Front,
                scale_denominator: DEFAULT_SCALE_DENOMINATOR,
                paper_origin_mm: [0.0, 0.0],
                title: None,
            },
            dimension: DimensionSpec {
                id: DimensionId::parse(C).unwrap(),
                anchors: ["v.x0.y0.z0", "v.x0.y0.z1"]
                    .map(|role| FeatureId::parse(&format!("fid1:{MEMBER}:member:{role}")).unwrap()),
                paper_offset_mm: 10.0,
                decimal_places: 0,
            },
            drafting: Vec::new(),
            layers: Vec::new(),
            views: Vec::new(),
            sections: Vec::new(),
            details: Vec::new(),
            sheet: None,
        })
        .unwrap();
        let pin = drawing.spec().source;
        let snapshot = ViewSnapshot::build(
            ViewPin::new(pin.manifest, pin.generation),
            scene,
            &Limits::default(),
        )
        .unwrap();
        (drawing, snapshot)
    }

    #[test]
    fn a_cut_member_draws_its_whole_boundary_not_a_fragment() {
        // Visual audit finding 1: a cut member's surviving box-edge features describe only
        // the start end-face ring, so the drawing published a single line while the 3D
        // view showed the whole cut solid. The wireframe now draws the evaluated boundary
        // of the cut body's own faces: the front view spans the kept ~2000 mm length
        // (20 mm on paper at 1:100) and the full 300 mm height.
        let (drawing, snapshot) = cut_member_snapshot();
        let view = drawing.spec().view.clone();
        let body = resolve_view(&drawing, &view, &snapshot).unwrap();
        let BodyProjection::Resolved(edges) = body else {
            panic!("a cut member resolves its boundary wireframe");
        };
        assert!(!edges.is_empty());
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for edge in &edges {
            for [x, y] in edge.paper_mm {
                low[0] = low[0].min(x);
                low[1] = low[1].min(y);
                high[0] = high[0].max(x);
                high[1] = high[1].max(y);
            }
        }
        assert!(
            high[0] - low[0] >= 19.0,
            "the kept length spans the view, not one line: {}",
            high[0] - low[0]
        );
        assert!(
            high[1] - low[1] >= 2.5,
            "the section height spans the view: {}",
            high[1] - low[1]
        );
        // Every edge keeps a semantic address of the document's member.
        for edge in &edges {
            assert_eq!(edge.feature.element(), drawing.spec().member);
        }
    }
}
