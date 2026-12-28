// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! F04 command application for `CreateStraightMember` (P03) and `CreatePolybeam` (P12): the
//! member counterparts of [`crate::engine::command::create_plate`].
//!
//! A member is a beam or a column with a required pinned profile and an optional pinned
//! material. The engine never touches USD: it validates the command, resolves the pinned
//! definitions through caller lookups, asks the kernel for the body (the section is centred on
//! the axis, width along the rolled `X_m`, height along `Y_m`; F06 sections 2, 4 and 6) and
//! returns the authored state, the body, the quantities and the declared footprint.
//!
//! Members keep their axis, roll, cuts and mesh in element-local coordinates. A rigid placement
//! is carried by the scene instance and USD Xform; it never changes shape or mass keys. The
//! world section orientation is the placement rotation applied after the local axis/roll frame.
//! Placement admission remains mandatory even though it does not enter body evaluation.
//!
//! A member with exactly two axis points is straight (P03); one with more is a polybeam (P12):
//! the one section is swept along the polyline, every interior vertex is mitred (G12), and the
//! volume is the effective section area times the path length.

use crate::engine::command::{
    AreaSource, CUT_VOLUME_ALGORITHM, MaterialInfo, MaterialLookup, Quantities, Volumes, map_cut,
    quantities_with_material, replay_cuts, replay_cuts_with_body,
};
use crate::engine::transaction::PriorOp;
use crate::kernel::StraightMember;
use crate::kernel::section::{Representation, SectionFailure, SectionMember, section_member};
use crate::kernel::straight_member;
use crate::kernel::sweep::{PathCode, Sweep, SweepFailure, SweepPath, sweep};
use crate::model::command::{
    CreatePolybeam, CreateStraightMember, CutRecord, MemberHoleRecord, MemberKind, SectionPlacement,
};
use crate::model::definition::{
    DeclaredAreaWarning, RectangleProfileSpec, SectionProfileSpec, SectionProperties,
};
use crate::model::section::{AreaConvention, CustomSection, SectionShape};
use beamcraft_engine::footprint::Footprint;
use beamcraft_engine::solid::SolidMesh;
use beamcraft_geom::{MemberFrame, Point3};
use beamcraft_kernel::diagnostic::{Failure, Field};
use beamcraft_kernel::ops::{Body, OpFailure};
use beamcraft_model::command::{CommandError, Placement};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};

/// Version label of the volume algorithm in the [`Quantities`] record of a rectangle member:
/// the effective section area (the declared catalogue area, else `width * height`) times the
/// axis length.
pub const MEMBER_VOLUME_ALGORITHM: &str =
    "pmass-member-area-x-length/1;rectangle;tolerance-policy-4";

/// Version label of the volume algorithm of a member of an A07.1 section: the effective section
/// area (the declared catalogue area, else the exact closed-form area with true arcs) times the
/// axis length. The mesh is still the detailed polygon outline; its volume is not this number.
pub const SECTION_VOLUME_ALGORITHM: &str =
    "pmass-member-area-x-length/1;section-exact-area;tolerance-policy-4";

/// Version label of the volume algorithm of a polybeam (P12): the effective section area (the
/// declared catalogue area, else the exact area) times the polyline path length. The G12 seal
/// cross-checks the mesh against the analytic truncated-prism value, which drops the mitres for
/// a section centred on the path.
pub const POLYBEAM_VOLUME_ALGORITHM: &str =
    "pmass-member-area-x-path-length/1;polybeam;tolerance-policy-4";

/// Labels that earlier slices stored for members. A stored record that carries one is a
/// superseded value: it reads as `stale` and is recomputed by the next edit that rewrites the
/// record; it is not corruption. The first two predate the P-Mass volume; the third is the
/// first-generation cut label, whose generation moved the operation digests into the member's
/// net signature.
pub const SUPERSEDED_MEMBER_ALGORITHMS: [&str; 3] = [
    "kernel-p03-straight-member-volume/1;tolerance-policy-3",
    "kernel-a07-section-member-volume/1;detailed-arcs-max(0.25mm,0.5%r);tolerance-policy-3",
    "kernel-a03-plane-cut-volume/1;tolerance-policy-3",
];

/// The content of a resolved immutable profile definition.
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileInfo {
    /// The first-scope centred rectangle.
    Rectangle {
        /// Section width in millimetres.
        width_mm: f64,
        /// Section height in millimetres.
        height_mm: f64,
        /// The section area the definition declares in mm2, if any (the catalogue area).
        declared_area_mm2: Option<f64>,
    },
    /// An A07.1 section family or custom outline.
    Section {
        /// The shape.
        shape: SectionShape,
        /// The section area the definition declares in mm2, if any (the catalogue area).
        declared_area_mm2: Option<f64>,
    },
}

impl ProfileInfo {
    /// Width and height of the section's bounding box in millimetres.
    pub fn extent_mm(&self) -> (f64, f64) {
        match self {
            Self::Rectangle {
                width_mm,
                height_mm,
                ..
            } => (*width_mm, *height_mm),
            Self::Section { shape, .. } => shape.extent_mm(),
        }
    }

    /// The declared (catalogue) area in mm2, if the definition carries one.
    pub const fn declared_area_mm2(&self) -> Option<f64> {
        match self {
            Self::Rectangle {
                declared_area_mm2, ..
            }
            | Self::Section {
                declared_area_mm2, ..
            } => *declared_area_mm2,
        }
    }

    /// The exact area computed from the parameters in mm2: `width * height` for a rectangle, the
    /// closed form with true arcs for a family, the shoelace area of a custom outline.
    pub fn exact_area_mm2(&self) -> f64 {
        match self {
            Self::Rectangle {
                width_mm,
                height_mm,
                ..
            } => width_mm * height_mm,
            Self::Section { shape, .. } => shape.exact_area_mm2(),
        }
    }

    /// The area a member's volume uses and where it came from: the declared catalogue area when
    /// the definition carries one, else the exact computed area. There is never no area.
    pub fn effective_area(&self) -> (f64, AreaSource) {
        match self.declared_area_mm2() {
            Some(area) => (area, AreaSource::Catalogue),
            None => (self.exact_area_mm2(), AreaSource::Computed),
        }
    }
}

/// Resolves a pinned profile digest. A digest with no definition is `NOT_FOUND`; a digest that
/// names a definition of another kind is `INVALID_ARGUMENT`.
pub type ProfileLookup<'a> = &'a dyn Fn(&ContentDigest) -> Result<ProfileInfo, CommandError>;

/// A lookup that knows no definition: any pinned profile is `NOT_FOUND`.
pub fn no_profiles(_: &ContentDigest) -> Result<ProfileInfo, CommandError> {
    Err(CommandError::new(
        ErrorCode::NotFound,
        "profile_digest",
        "profile definition is not in the model",
    ))
}

/// The authored state of one member: exactly the inputs F04 section 4 stores in the model layer.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthoredMember {
    /// Three axis points describe a circular arc instead of polyline chords (P13).
    pub curved: bool,
    /// Full element identity.
    pub id: ElementId,
    /// Beam or column.
    pub kind: MemberKind,
    /// Label.
    pub name: String,
    /// Authored integer part class (P15); zero is the default.
    pub class: i32,
    /// World path points in order: exactly two for a straight member, more for a polybeam.
    /// While the member is bound to a grid these are **derived** from the grid frame and the
    /// stored local points at read time, never stored.
    pub axis_points_mm: Vec<[f64; 3]>,
    /// The explicit grid binding (T01.8): `Some` while the member follows a grid frame.
    pub follow: Option<GridFollow>,
    /// Pinned profile definition.
    pub profile: ContentDigest,
    /// Explicit roll; `None` is zero. A polybeam has no authored roll: the G12 sweep carries the
    /// section parallel-transported.
    pub roll_rad: Option<f64>,
    /// Position of the section about the axis (P14); `None` is the centred default.
    pub section_placement: Option<SectionPlacement>,
    /// Rigid placement as submitted.
    pub placement: Placement,
    /// Pinned material definition, if any.
    pub material: Option<ContentDigest>,
    /// The owned `plane_cut` operation records (A03, amendment A-2), replayed in ascending
    /// ordinal order. Empty means an uncut member.
    pub cuts: Vec<CutRecord>,
    /// The owned member-hole operation records (A04.2, the F06 member-hole amendment), stored
    /// in the member frame and replayed in ascending ordinal order after the plane cuts. Empty
    /// means a member without holes.
    pub hole_records: Vec<MemberHoleRecord>,
}

/// One explicit grid binding of a member (T01.8): the member follows the grid's frame, its
/// world axis points are derived from these grid-local points at read time, and a shared-grid
/// edit never rewrites the member.
#[derive(Debug, Clone, PartialEq)]
pub struct GridFollow {
    /// The followed grid's identity.
    pub grid: ElementId,
    /// The member's axis points in the grid's local frame; `z` is kept as authored.
    pub local_axis_mm: Vec<[f64; 3]>,
    /// The grid frame at bind time; `None` for records stored before the field existed, which
    /// follow the axis points only.
    pub frame: Option<beamcraft_model::grid::GridFrameSnapshot>,
}

/// Maps a member's element-local axis points into the grid's local frame (T01.8): the
/// member's placement is applied first, so the grid-local record holds the member's true
/// world axis (issue 549). `z` is kept as placed.
pub fn grid_local_axis(
    grid: &beamcraft_model::grid::Grid,
    placement: &Placement,
    element_local: &[[f64; 3]],
) -> Vec<[f64; 3]> {
    element_local
        .iter()
        .map(|point| {
            let [x, y, z] = crate::engine::transform::placement_to_world(placement, *point);
            let [lx, ly] = beamcraft_engine::grid_edit::world_to_local(grid, [x, y]);
            [lx, ly, z]
        })
        .collect()
}

/// Maps grid-local member axis points back through the grid's current frame and then into
/// the member's element-local frame (T01.8), the inverse of [`grid_local_axis`]: every
/// consumer applies the member's placement on top, so the derived axis must be local.
pub fn grid_world_axis(
    grid: &beamcraft_model::grid::Grid,
    placement: &Placement,
    local: &[[f64; 3]],
) -> Vec<[f64; 3]> {
    local
        .iter()
        .map(|[x, y, z]| {
            let [wx, wy] = beamcraft_engine::grid_edit::local_to_world(grid, [*x, *y]);
            crate::engine::transform::placement_to_local(placement, [wx, wy, *z])
        })
        .collect()
}

/// The member's placement as the world sees it while bound (T01.8, contract §7.5 O-G5): the
/// stored placement conjugated by the rigid motion the grid made since the binding's frame
/// snapshot. Every consumer derives the world from the placement, so composing the frame delta
/// onto it moves the section orientation, the roll and every element-local record (cuts,
/// holes) together with the derived axis, rigidly. `None` for a binding without a frame
/// snapshot — records stored before the field existed follow the axis points only, exactly as
/// they always did.
pub fn grid_followed_placement(
    grid: &beamcraft_model::grid::Grid,
    follow: &GridFollow,
    placement: &Placement,
) -> Option<Placement> {
    let frame = follow.frame?;
    // The frame rotation angles; both quaternions are unit by grid admission.
    let delta = 2.0 * f64::atan2(grid.orientation_zw[0], grid.orientation_zw[1])
        - 2.0 * f64::atan2(frame.orientation_zw[0], frame.orientation_zw[1]);
    let (s, c) = (delta / 2.0).sin_cos();
    let (rs, rc) = delta.sin_cos();
    let turn = |p: [f64; 2]| [rc * p[0] - rs * p[1], rs * p[0] + rc * p[1]];
    // D = G ∘ G_bind⁻¹ as a placement: the delta rotation about the world Z axis, then the
    // translation `t_g - R_delta · t_b`.
    let bind_turned = turn(frame.translation_mm);
    let d = [
        grid.translation_mm[0] - bind_turned[0],
        grid.translation_mm[1] - bind_turned[1],
    ];
    let [qx, qy, qz, qw] = placement.orientation_xyzw;
    // D composed onto the placement: the delta rotation first, then the placement's own.
    // Renormalized: a unit product can push one component past 1.0 by an ulp, and the stored
    // component bound refuses that.
    let q = [
        c * qx - s * qy,
        s * qx + c * qy,
        c * qz + s * qw,
        c * qw - s * qz,
    ];
    let norm = (q[0] * q[0] + q[1] * q[1] + (q[2] * q[2] + q[3] * q[3])).sqrt();
    let [tx, ty, tz] = placement.translation_mm;
    let turned = turn([tx, ty]);
    Some(Placement {
        translation_mm: [turned[0] + d[0], turned[1] + d[1], tz],
        orientation_xyzw: [q[0] / norm, q[1] / norm, q[2] / norm, q[3] / norm],
    })
}

impl AuthoredMember {
    /// The authored fields of an accepted straight-member command.
    pub fn from_command(command: &CreateStraightMember) -> Self {
        Self {
            id: command.new_id,
            kind: command.kind,
            name: command.name.clone(),
            class: command.class,
            curved: false,
            axis_points_mm: vec![command.axis_points_mm[0], command.axis_points_mm[1]],
            follow: None,
            profile: command.profile_digest,
            roll_rad: command.roll_rad,
            section_placement: command.section_placement,
            placement: command.placement,
            material: command.material_digest,
            cuts: Vec::new(),
            hole_records: Vec::new(),
        }
    }

    /// The authored fields of an accepted polybeam command.
    pub fn from_polybeam(command: &CreatePolybeam) -> Self {
        Self {
            id: command.new_id,
            kind: command.kind,
            name: command.name.clone(),
            class: command.class,
            curved: false,
            axis_points_mm: command.path_points_mm.clone(),
            follow: None,
            profile: command.profile_digest,
            roll_rad: None,
            section_placement: None,
            placement: command.placement,
            material: command.material_digest,
            cuts: Vec::new(),
            hole_records: Vec::new(),
        }
    }

    /// The `CreateStraightMember` that would author exactly this state, or `None` for a
    /// polybeam member.
    pub fn to_command(&self) -> Option<CreateStraightMember> {
        if self.curved {
            return None;
        }
        let [p1, p2] = self.axis_points_mm.as_slice() else {
            return None;
        };
        Some(CreateStraightMember {
            new_id: self.id,
            kind: self.kind,
            name: self.name.clone(),
            class: self.class,
            axis_points_mm: [*p1, *p2],
            profile_digest: self.profile,
            placement: self.placement,
            roll_rad: self.roll_rad,
            section_placement: self.section_placement,
            material_digest: self.material,
        })
    }

    /// The `CreatePolybeam` that would author exactly this state, or `None` for a straight
    /// member.
    pub fn to_polybeam_command(&self) -> Option<CreatePolybeam> {
        if self.curved || self.axis_points_mm.len() < 3 {
            return None;
        }
        Some(CreatePolybeam {
            new_id: self.id,
            kind: self.kind,
            name: self.name.clone(),
            class: self.class,
            path_points_mm: self.axis_points_mm.clone(),
            profile_digest: self.profile,
            placement: self.placement,
            material_digest: self.material,
        })
    }
}

/// A member evaluated by the kernel: the sealed body and its section.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberBody {
    /// The certified mesh, as every body offers it to the derived layer and the view. For a
    /// section its arcs are polygons, so `solid.volume_mm3()` (the mesh volume) can differ from
    /// [`Self::volume_mm3`] by the arc approximation: at most about `pi/3 * r * s` of area per
    /// quarter arc of radius `r` and sagitta `s <= max(0.25 mm, 0.5 % r)`, times the length.
    pub solid: SolidMesh,
    /// Achieved swept-surface chord bound for a circular path, in millimetres.
    pub arc_deviation_mm: Option<f64>,
    /// The resolved profile the body was built from.
    pub profile: ProfileInfo,
    /// Width of the section's bounding box in millimetres.
    pub width_mm: f64,
    /// Height of the section's bounding box in millimetres.
    pub height_mm: f64,
    /// The physical length of the solid along the axis in millimetres: the axis length moved by
    /// the P14 end offsets (equal to it for the default placement).
    pub axis_length_mm: f64,
    /// The effective section area in mm2 (declared catalogue area, else the exact area).
    pub section_area_mm2: f64,
    /// Where the effective area came from.
    pub area_source: AreaSource,
    /// NET volume in cubic millimetres. Without operations this is the P-Mass gross
    /// `section_area_mm2 * axis_length_mm`; with operations it is that gross minus
    /// [`Self::removed_volume_mm3`], so the gross a reader compares across revisions stays the
    /// nominal one while the drop stays certified on the meshes.
    pub volume_mm3: f64,
    /// Volume removed by the member's operations in mm3, measured as the mesh before them minus
    /// the mesh after (`0.0` without operations).
    pub removed_volume_mm3: f64,
    /// Version label of the volume algorithm.
    pub algorithm: &'static str,
}

fn map_kernel(failure: &Failure) -> CommandError {
    failure.diagnostics().next().map_or(
        CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "geometry",
            "geometry evaluation failed",
        ),
        |d| {
            let field = match d.field {
                Field::Axis => "axis_points_mm",
                Field::Section => "profile",
                Field::Roll => "roll_rad",
                Field::SectionPlacement => "section_placement",
                _ => "geometry",
            };
            CommandError::new(d.code.f04_code(), field, "geometry evaluation failed")
        },
    )
}

fn map_section(failure: &SectionFailure) -> CommandError {
    match failure {
        SectionFailure::Frame(f) => map_kernel(f),
        other => CommandError::new(other.f04_code(), "profile", "section evaluation failed"),
    }
}

/// Maps a G12 sweep refusal to the command field that caused it.
fn map_sweep(failure: &SweepFailure) -> CommandError {
    let (field, message) = match failure {
        SweepFailure::Section(_) | SweepFailure::Profile(_) => {
            ("profile", "section evaluation failed")
        }
        SweepFailure::Path(PathCode::TooManyVertices) => (
            "path_points_mm",
            "the swept mesh would exceed the 4096-vertex budget of one member: a shorter arc, \
             fewer path points or a section with fewer outline points fits",
        ),
        SweepFailure::Path(PathCode::DeviationUnreachable) => (
            "path_points_mm",
            "the 0.1 mm chord bound needs more than 1021 facets on this arc: split it into \
             shorter arcs",
        ),
        SweepFailure::Path(_) => ("path_points_mm", "polybeam path evaluation failed"),
        SweepFailure::Body(_) => ("geometry", "polybeam body certification failed"),
    };
    CommandError::new(failure.f04_code(), field, message)
}

/// Resolve the minor circular arc from endpoints, radius and an oriented plane normal.
/// The on-arc point lies on `normal × (end-start)` side of the chord. Negating the normal
/// selects the other side. No arbitrary world plane is inferred.
pub fn arc_from_radius(
    start: [f64; 3],
    end: [f64; 3],
    radius_mm: f64,
    normal: [f64; 3],
) -> Result<[[f64; 3]; 3], CommandError> {
    let invalid = || {
        CommandError::new(
            ErrorCode::InvalidArgument,
            "arc",
            "endpoints, radius and perpendicular plane normal must define a finite minor arc",
        )
    };
    if start
        .iter()
        .chain(end.iter())
        .chain(normal.iter())
        .any(|v| !v.is_finite())
        || !radius_mm.is_finite()
    {
        return Err(CommandError::new(
            ErrorCode::NonFiniteNumber,
            "arc",
            "arc arguments must be finite",
        ));
    }
    if radius_mm <= 0.0 {
        return Err(invalid());
    }
    if radius_mm > 1e6 || start.iter().chain(end.iter()).any(|v| v.abs() > 1e9) {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "arc",
            "arc arguments exceed coordinate or dimension cap",
        ));
    }
    let a = Point3::new(start[0], start[1], start[2]);
    let b = Point3::new(end[0], end[1], end[2]);
    let chord = a.vector_to(b).map_err(|_| invalid())?;
    let length = chord.norm().map_err(|_| invalid())?;
    let n = beamcraft_geom::Vec3::new(normal[0], normal[1], normal[2])
        .and_then(|v| v.normalized())
        .map_err(|_| invalid())?;
    if length <= 0.0
        || length > 2.0 * radius_mm
        || n.dot(chord).map_err(|_| invalid())?.abs() > 1e-9 * length
    {
        return Err(invalid());
    }
    let side = n
        .cross(chord)
        .and_then(|v| v.normalized())
        .map_err(|_| invalid())?;
    let half = length / 2.0;
    let height = half * half / (radius_mm + (radius_mm * radius_mm - half * half).sqrt());
    let midpoint = a
        .translated(chord.scaled(0.5).map_err(|_| invalid())?)
        .map_err(|_| invalid())?;
    let on = midpoint
        .translated(side.scaled(height).map_err(|_| invalid())?)
        .map_err(|_| invalid())?;
    Ok([start, [on.x, on.y, on.z], end])
}

/// Total polyline path length in millimetres. A stored axis is untrusted input, so a
/// non-finite chord or sum is a refusal, never a silent quantity.
fn path_length_mm(points: &[[f64; 3]]) -> Result<f64, CommandError> {
    let mut total = 0.0;
    for (a, b) in points.iter().zip(points.iter().skip(1)) {
        let [ax, ay, az] = *a;
        let [bx, by, bz] = *b;
        let d = [bx - ax, by - ay, bz - az];
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if !length.is_finite() {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "axis_points_mm",
                "a path chord has no finite length",
            ));
        }
        total += length;
    }
    if !total.is_finite() {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "axis_points_mm",
            "the path length exceeds the finite range",
        ));
    }
    Ok(total)
}

/// The centred rectangle of a first-scope profile as an admitted custom outline, the section
/// the G12 sweep polygon is built from. The admission is the rectangle's own rule: the values
/// are re-checked because a committed definition is untrusted input.
fn rectangle_outline(
    width_mm: f64,
    height_mm: f64,
    declared_area_mm2: Option<f64>,
) -> Result<SectionShape, CommandError> {
    RectangleProfileSpec {
        width_mm,
        height_mm,
        section: SectionProperties {
            area_mm2: declared_area_mm2,
            ..SectionProperties::default()
        },
    }
    .validate()?;
    let (x, y) = (width_mm / 2.0, height_mm / 2.0);
    Ok(SectionShape::Custom(CustomSection {
        outer: vec![[-x, -y], [x, -y], [x, y], [-x, y]],
        cavities: Vec::new(),
    }))
}

/// The evaluated body pieces of one member path: the certified mesh, the axis length, the
/// volume algorithm label and, when operations replayed, their certified `(net, removed)`
/// volumes in mm3.
type EvaluatedBody = (SolidMesh, f64, &'static str, Option<(f64, f64)>);

/// The body of a polybeam: the one section swept along the polyline path (G12), every interior
/// vertex mitred. The quantity of record stays analytic — the effective section area times the
/// path length; a cut replaces both mesh and volume with the certified replay result.
fn evaluate_polybeam_body(
    authored: &AuthoredMember,
    profile: &ProfileInfo,
    points: &[[f64; 3]],
    arc_deviation: &mut Option<f64>,
) -> Result<EvaluatedBody, CommandError> {
    let shape = match profile {
        ProfileInfo::Rectangle {
            width_mm,
            height_mm,
            declared_area_mm2,
        } => rectangle_outline(*width_mm, *height_mm, *declared_area_mm2)?,
        ProfileInfo::Section { shape, .. } => shape.clone(),
    };
    let path = if authored.curved {
        let [start, on, end] = points else {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "arc_points_mm",
                "an arc requires three points",
            ));
        };
        if authored.roll_rad.is_some() {
            return Err(CommandError::new(
                ErrorCode::UnsupportedProperty,
                "roll_rad",
                "a curved path uses transported section orientation",
            ));
        }
        SweepPath::Arc {
            start: Point3::new(start[0], start[1], start[2]),
            on: Point3::new(on[0], on[1], on[2]),
            end: Point3::new(end[0], end[1], end[2]),
        }
    } else {
        SweepPath::Polyline(
            points
                .iter()
                .map(|p| Point3::new(p[0], p[1], p[2]))
                .collect(),
        )
    };
    let swept = sweep(&Sweep {
        path,
        shape,
        // The detailed outline of the section, like a straight member of the same section.
        representation: Representation::Detailed,
        // Unused by a pure polyline, which has no curve; a positive value is required anyway.
        // The recorded modeling tolerance (maintainer decision of 2026-12-13 on upstream
        // #769): the default chord deviation of a curved member, long arcs included, is
        // 0.1 mm.
        chord_deviation_mm: 0.1,
    })
    .map_err(|failure| map_sweep(&failure))?;
    *arc_deviation = swept.chord_deviation_bound_mm();
    let path_length_mm = swept
        .arc_length_mm()
        .map_or_else(|| path_length_mm(points), Ok)?;
    if authored.cuts.is_empty() {
        let solid = crate::engine::solid_mesh::from_sweep(&swept);
        let volume = None;
        Ok((
            solid,
            path_length_mm,
            if authored.curved {
                "pmass-member-area-x-arc-length/1;curved-beam;tolerance-policy-4"
            } else {
                POLYBEAM_VOLUME_ALGORITHM
            },
            volume,
        ))
    } else {
        let solid = replay_cuts(
            swept.body(),
            crate::engine::solid_mesh::from_sweep(&swept),
            &authored.cuts,
        )?;
        let volume = solid.volume_mm3();
        // The swept body's gross is not the analytic `area x path length` (the mitres are not),
        // so the polybeam keeps the certified mesh volume as its net and reports no removed
        // volume; its gross baseline stays the mesh one.
        Ok((
            solid,
            path_length_mm,
            CUT_VOLUME_ALGORITHM,
            Some((volume, 0.0)),
        ))
    }
}

/// Net area in mm2 of the detailed polygon outline of a section shape, as the kernel generates
/// it for the mesh (shoelace of the polygon, radii as chords on the arcs). It is a display and
/// geometry figure only: quantities use the exact area ([`ProfileInfo::effective_area`]).
pub fn section_outline_area_mm2(shape: &SectionShape) -> Result<f64, CommandError> {
    let result = section_member(&SectionMember {
        start: Point3::new(0.0, 0.0, 0.0),
        end: Point3::new(0.0, 0.0, 1000.0),
        shape: shape.clone(),
        representation: Representation::Detailed,
        roll_rad: None,
        placement: SectionPlacement::default(),
    })
    .map_err(|failure| map_section(&failure))?;
    Ok(result.net_area_mm2())
}

/// The warning for a declared section area that differs from its declared convention's
/// reference area by more than 1 percent (owner decision D3: a warning, never a refusal; the
/// comparison is with the closed-form area, never the polygon of the mesh). The reference is
/// like-for-like (owner decision of 2026-11-15): a row declared in the exact convention is
/// compared against the exact closed-form area of the section, and a row declared in the
/// nominal sharp convention (EN 10365 publishes its UPN 8-percent rows that way, without a
/// fillet allowance) against the nominal sharp-cornered value — so the check stays a
/// full-strength typo detector on h, b, s and t either way, while the radii remain pinned by
/// the family's geometric admission rules. `None` when no area is declared, when it agrees,
/// when the shape is not admitted, or when the convention has no reference for the shape
/// (admission refuses that combination; the declared value stays authoritative and the
/// failure surfaces where the body is built). The `kernel_mm2` field of the warning carries
/// the reference area.
pub fn declared_section_area_warning(spec: &SectionProfileSpec) -> Option<DeclaredAreaWarning> {
    spec.section.area_mm2?;
    spec.shape.validate().ok()?;
    let reference = match spec.section.area_convention {
        AreaConvention::ExactFilleted => spec.shape.exact_area_mm2(),
        AreaConvention::NominalSharp => spec.shape.nominal_sharp_area_mm2()?,
    };
    spec.declared_area_warning(reference)
}

/// The certified frame of a straight member's chord in element coordinates: where the
/// section sits and how it is turned before the element placement moves it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemberChord {
    /// The axis start `p1`, element-local millimetres; the origin of the frame.
    pub start_mm: [f64; 3],
    /// The rolled section frame's `X_m`, `Y_m` and `Z_m` axes in element coordinates.
    pub axes: [[f64; 3]; 3],
    /// The axis length `|p2 - p1|` in millimetres, before any end offset.
    pub axis_length_mm: f64,
}

/// The one construction of a straight member's frame, shared by every reader of it:
/// [`evaluate_member`] replays hole records through it, [`member_hole_input`] hands it to
/// the generated-hole decision and the IFC export writes it as the position of a swept
/// solid. `None` for a curved member or a polybeam: it has no straight chord.
pub fn straight_chord(
    authored: &AuthoredMember,
    profile: &ProfileInfo,
) -> Result<Option<MemberChord>, CommandError> {
    if authored.curved || authored.axis_points_mm.len() != 2 {
        return Ok(None);
    }
    let frame_refused = || {
        CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "axis_points_mm",
            "member frame could not be built",
        )
    };
    let (Some(start), Some(end)) = (
        authored.axis_points_mm.first(),
        authored.axis_points_mm.get(1),
    ) else {
        return Err(frame_refused());
    };
    let (width_mm, height_mm) = profile.extent_mm();
    let frame = MemberFrame::new(
        Point3::new(start[0], start[1], start[2]),
        Point3::new(end[0], end[1], end[2]),
        width_mm,
        height_mm,
        authored.roll_rad,
    )
    .map_err(|_| frame_refused())?;
    let basis = frame.frame();
    let axis = |v: &beamcraft_geom::Vec3| [v.x(), v.y(), v.z()];
    Ok(Some(MemberChord {
        start_mm: *start,
        axes: [axis(&basis.x()), axis(&basis.y()), axis(&basis.z())],
        axis_length_mm: frame.scale().axis_length_mm(),
    }))
}

/// The member-side facts the generated-hole decision of a bolt group reads (the F06
/// member-hole amendment section 3, [`crate::engine::bolt::MemberHoleInput`]): the certified
/// frame of the member's straight chord — the same construction [`evaluate_member`] replays
/// hole records through, by [`straight_chord`] — in element coordinates and turned into world
/// coordinates by the placement, with the world position of the frame origin and the world
/// faces the adapter carries. `faces` may be empty: the decision then finds no crossed
/// material and writes no record. A curved member or polybeam reports `straight = false`, and
/// its decision refuses honestly instead of reading a frame its replay would refuse.
pub fn member_hole_input(
    authored: &AuthoredMember,
    profile: &ProfileInfo,
    faces: crate::engine::bolt::Faces,
) -> Result<crate::engine::bolt::MemberHoleInput, CommandError> {
    authored.placement.validate()?;
    let chord = straight_chord(authored, profile)?;
    let straight = chord.is_some();
    let element_frame = chord.map_or([[0.0; 3]; 3], |chord| chord.axes);
    let turn = |v: [f64; 3]| {
        beamcraft_engine::solid::rotate_vector(v, authored.placement.orientation_xyzw)
    };
    let [tx, ty, tz] = authored.placement.translation_mm;
    let world = |[x, y, z]: [f64; 3]| {
        let t = turn([x, y, z]);
        [t[0] + tx, t[1] + ty, t[2] + tz]
    };
    let origin = authored.axis_points_mm.first().copied().ok_or_else(|| {
        CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "axis_points_mm",
            "member frame could not be built",
        )
    })?;
    Ok(crate::engine::bolt::MemberHoleInput {
        i_section: matches!(profile, ProfileInfo::Section {shape: SectionShape::Parametric(section), ..}
            if section.family() == crate::model::section::SectionFamily::IShape),
        faces,
        frame: [
            turn(element_frame[0]),
            turn(element_frame[1]),
            turn(element_frame[2]),
        ],
        origin_mm: world(origin),
        element_frame,
        straight,
    })
}

/// Evaluates an authored member with its resolved profile. The profile values are re-admitted
/// because a committed definition is untrusted input. A rectangle keeps the P03 box builder (and
/// its exact bytes); a section family or custom outline is the kernel's detailed A07.1 outline
/// extruded along the axis for the mesh. The volume is `effective area x axis length`, where the
/// effective area is the declared catalogue area when the profile carries one, else the exact
/// computed area (P-Mass).
///
/// Placement is validated but excluded from the local body and its keys. The scene instance
/// applies the complete rigid transform for bounds, picking, features and display.
pub fn evaluate_member(
    authored: &AuthoredMember,
    profile: ProfileInfo,
) -> Result<MemberBody, CommandError> {
    evaluate_member_with_replay(authored, profile, None)
}

pub(super) fn evaluate_member_with_replay(
    authored: &AuthoredMember,
    profile: ProfileInfo,
    replay: Option<&mut crate::engine::member_hole::MemberReplay>,
) -> Result<MemberBody, CommandError> {
    let probe = crate::engine::member_probe::start(authored.hole_records.len());
    let result = evaluate_member_with_probe(authored, profile, replay);
    probe.finish(&result);
    result
}

fn evaluate_member_with_probe(
    authored: &AuthoredMember,
    profile: ProfileInfo,
    replay: Option<&mut crate::engine::member_hole::MemberReplay>,
) -> Result<MemberBody, CommandError> {
    authored.placement.validate()?;
    // A hole record replays through the kernel's section-aware member-hole operation, which
    // serves straight members of every profile family (the rectangle and the A07.1 sections,
    // faceted walls included); a curved member or polybeam has no straight X-extrusion body.
    if !authored.hole_records.is_empty() && (authored.curved || authored.axis_points_mm.len() > 2) {
        return Err(crate::engine::member_hole::pending_member_holes(
            "a member hole needs a straight member; curved members and polybeams are not served",
        ));
    }
    let points: Vec<Point3> = authored
        .axis_points_mm
        .iter()
        .map(|p| Point3::new(p[0], p[1], p[2]))
        .collect();
    let (width_mm, height_mm) = profile.extent_mm();
    let (section_area_mm2, area_source) = profile.effective_area();
    // The P14 end offsets lengthen or shorten the solid along the axis; the kernel builders
    // validate the offsets and refuse a non-positive net length.
    let section_placement = authored.section_placement.unwrap_or_default();
    let length_delta_mm = section_placement.end_offset_mm - section_placement.start_offset_mm;
    SectionProperties {
        area_mm2: profile.declared_area_mm2(),
        ..SectionProperties::default()
    }
    .validate()?;
    let mut arc_deviation_mm = None;
    let (solid, axis_length_mm, algorithm, cut_volumes) = if authored.curved || points.len() > 2 {
        evaluate_polybeam_body(
            authored,
            &profile,
            &authored.axis_points_mm,
            &mut arc_deviation_mm,
        )?
    } else {
        let Some((start, end)) = points.first().zip(points.last()).map(|(a, b)| (*a, *b)) else {
            return Err(CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "axis_points_mm",
                "the member axis has no ends",
            ));
        };
        match &profile {
            ProfileInfo::Rectangle {
                width_mm,
                height_mm,
                declared_area_mm2,
            } => {
                // The declared area is admitted with the rectangle's own rule (it must agree with
                // width x height within 0.1 percent), so a direct engine caller cannot pair a
                // rectangle with an area that would give a different volume.
                RectangleProfileSpec {
                    width_mm: *width_mm,
                    height_mm: *height_mm,
                    section: SectionProperties {
                        area_mm2: *declared_area_mm2,
                        ..SectionProperties::default()
                    },
                }
                .validate()?;
                let result = straight_member(StraightMember {
                    start,
                    end,
                    width_mm: *width_mm,
                    height_mm: *height_mm,
                    roll_rad: authored.roll_rad,
                    placement: section_placement,
                })
                .map_err(|failure| map_kernel(&failure))?;
                // The kernel succeeded, so the frame exists; the same frame gives the same length.
                let frame = MemberFrame::new(start, end, *width_mm, *height_mm, authored.roll_rad)
                    .map_err(|_| {
                        CommandError::new(
                            ErrorCode::UnsupportedGeometry,
                            "axis_points_mm",
                            "member frame could not be built",
                        )
                    })?;
                let axis_length_mm = frame.scale().axis_length_mm() + length_delta_mm;
                // The cuts replace both the mesh and the analytic volume with the certified replay
                // result; without one the P-Mass `area x length` volume stands.
                let (solid, cut_volumes) =
                    if authored.cuts.is_empty() && authored.hole_records.is_empty() {
                        (SolidMesh::from_box(&result), None)
                    } else {
                        let body = Body::from_plate(&result).map_err(|f: OpFailure| map_cut(&f))?;
                        let gross_mesh_mm3 = SolidMesh::from_box(&result).volume_mm3();
                        // The hole records first, over the straight prism the kernel's
                        // member-hole operation serves, then the plane cuts over the holed body:
                        // a cut end is no longer a prism cap, but the plane cut takes any
                        // certified single-shell body (the plates replay in the same order).
                        let (base, body) = if authored.hole_records.is_empty() {
                            (SolidMesh::from_box(&result), body)
                        } else {
                            crate::engine::member_hole::replay_member_holes(
                                &frame.frame(),
                                &body,
                                authored,
                                &profile,
                                replay,
                            )?
                        };
                        let (solid, _) = replay_cuts_with_body(&body, base, &authored.cuts)?;
                        // The measured rule of the plate volumes: the removed volume is the mesh
                        // before the operations minus the mesh after them, and the net anchors to
                        // the P-Mass gross. The gross box is exact, so this is the certified mesh
                        // net of the box members.
                        let removed_mm3 = gross_mesh_mm3 - solid.volume_mm3();
                        let gross_mm3 = section_area_mm2 * axis_length_mm;
                        (solid, Some((gross_mm3 - removed_mm3, removed_mm3)))
                    };
                (
                    solid,
                    axis_length_mm,
                    if cut_volumes.is_some() {
                        CUT_VOLUME_ALGORITHM
                    } else {
                        MEMBER_VOLUME_ALGORITHM
                    },
                    cut_volumes,
                )
            }
            ProfileInfo::Section { shape, .. } => {
                shape.validate()?;
                let result = section_member(&SectionMember {
                    start,
                    end,
                    shape: shape.clone(),
                    representation: Representation::Detailed,
                    roll_rad: authored.roll_rad,
                    placement: section_placement,
                })
                .map_err(|failure| map_section(&failure))?;
                if authored.cuts.is_empty() && authored.hole_records.is_empty() {
                    (
                        crate::engine::solid_mesh::from_section(&result),
                        result.axis_length_mm(),
                        SECTION_VOLUME_ALGORITHM,
                        None,
                    )
                } else {
                    // The same certified replay as the rectangle: the hole records first,
                    // through the member's own frame, then the cuts over the holed body.
                    let frame =
                        MemberFrame::new(start, end, width_mm, height_mm, authored.roll_rad)
                            .map_err(|_| {
                                CommandError::new(
                                    ErrorCode::UnsupportedGeometry,
                                    "axis_points_mm",
                                    "member frame could not be built",
                                )
                            })?;
                    let gross_mesh_mm3 =
                        crate::engine::solid_mesh::from_section(&result).volume_mm3();
                    let (base, body) = if authored.hole_records.is_empty() {
                        (
                            crate::engine::solid_mesh::from_section(&result),
                            result.body().clone(),
                        )
                    } else {
                        crate::engine::member_hole::replay_member_holes(
                            &frame.frame(),
                            result.body(),
                            authored,
                            &profile,
                            replay,
                        )?
                    };
                    let (solid, _) = replay_cuts_with_body(&body, base, &authored.cuts)?;
                    // The measured rule of the plate volumes: the removed volume is the mesh
                    // before the operations minus the mesh after them, and the net anchors to
                    // the P-Mass gross. Both meshes belong to the faceted outline, so the drop
                    // stays certified there; the raw mesh volume after the operations belongs
                    // to a different baseline than the analytic gross and would misstate the
                    // drop by the arc approximation times the length (the tube-hole constant).
                    let removed_mm3 = gross_mesh_mm3 - solid.volume_mm3();
                    let gross_mm3 = section_area_mm2 * result.axis_length_mm();
                    (
                        solid,
                        result.axis_length_mm(),
                        CUT_VOLUME_ALGORITHM,
                        Some((gross_mm3 - removed_mm3, removed_mm3)),
                    )
                }
            }
        }
    };
    let (volume_mm3, removed_volume_mm3) =
        cut_volumes.unwrap_or((section_area_mm2 * axis_length_mm, 0.0));
    if !volume_mm3.is_finite() || volume_mm3 <= 0.0 {
        return Err(CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "profile",
            "section area or volume is not a positive finite number",
        ));
    }
    Ok(MemberBody {
        solid,
        arc_deviation_mm,
        profile,
        width_mm,
        height_mm,
        axis_length_mm,
        section_area_mm2,
        area_source,
        volume_mm3,
        removed_volume_mm3,
        algorithm,
    })
}

/// The quantity records of a member body with the physical material of the element. Without
/// operations gross and net are one value; with operations the gross stays the nominal
/// `effective area x axis length` and the net carries the certified removed volume (the plate
/// rule: a gross that ignores the operations and a net that does not).
pub fn member_quantities(
    body: &MemberBody,
    material: Option<MaterialInfo>,
) -> Result<Quantities, CommandError> {
    let volumes = Volumes {
        gross_mm3: body.volume_mm3 + body.removed_volume_mm3,
        removed_mm3: body.removed_volume_mm3,
        net_mm3: body.volume_mm3,
    };
    let mut quantities = quantities_with_material(volumes, body.algorithm, material)?;
    quantities.section_area_mm2 = Some(body.section_area_mm2);
    quantities.area_source = Some(body.area_source);
    Ok(quantities)
}

/// Everything one accepted `CreateStraightMember` produces for the layers and the host.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateMemberOutcome {
    /// The authored state for the model layer.
    pub authored: AuthoredMember,
    /// The evaluated body for the derived layer.
    pub body: MemberBody,
    /// Quantity records.
    pub quantities: Quantities,
    /// Declared read and write sets.
    pub footprint: Footprint,
    /// Digest of the typed arguments, for replay and reuse decisions.
    pub fingerprint: ContentDigest,
}

/// Applies `CreateStraightMember` to an isolated draft in memory: argument admission, duplicate
/// id, the pinned profile (required) and material (optional) in that order, then geometry.
/// Nothing is published.
pub fn create_straight_member(
    command: &CreateStraightMember,
    existing: &dyn Fn(&ElementId) -> bool,
    profiles: ProfileLookup<'_>,
    materials: MaterialLookup<'_>,
) -> Result<CreateMemberOutcome, CommandError> {
    command.validate_arguments()?;
    if existing(&command.new_id) {
        return Err(CommandError::new(
            ErrorCode::DuplicateId,
            "new_id",
            "element id is already owned",
        ));
    }
    let profile = profiles(&command.profile_digest)?;
    let material = command
        .material_digest
        .as_ref()
        .map(materials)
        .transpose()?;
    let footprint = Footprint::for_create_member(
        command.new_id,
        command.profile_digest,
        command.material_digest,
    )?;
    let authored = AuthoredMember::from_command(command);
    let body = evaluate_member(&authored, profile)?;
    let quantities = member_quantities(&body, material)?;
    Ok(CreateMemberOutcome {
        fingerprint: command.content_fingerprint()?,
        authored,
        body,
        quantities,
        footprint,
    })
}

/// One accepted member command, bound to its operation.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberTransaction {
    /// The operation id bound to this application.
    pub op_id: OpId,
    /// Authored state, body, quantities, footprint and fingerprint.
    pub outcome: CreateMemberOutcome,
}

/// The decision of [`admit_create_member`].
#[derive(Debug, Clone, PartialEq)]
pub enum MemberAdmission {
    /// A new operation: apply it.
    Apply(Box<MemberTransaction>),
    /// The same operation with identical content was already accepted: change nothing.
    Replay,
}

/// Admits one `CreateStraightMember`: an already accepted `op_id` is decided first (identical
/// content is a replay, different content `OP_ID_REUSE`), a new one is validated and evaluated.
pub fn admit_create_member(
    op_id: OpId,
    command: &CreateStraightMember,
    prior: PriorOp,
    existing: &dyn Fn(&ElementId) -> bool,
    profiles: ProfileLookup<'_>,
    materials: MaterialLookup<'_>,
) -> Result<MemberAdmission, CommandError> {
    match prior {
        PriorOp::Accepted { fingerprint } => {
            if command.content_fingerprint()? == fingerprint {
                Ok(MemberAdmission::Replay)
            } else {
                Err(CommandError::new(
                    ErrorCode::OpIdReuse,
                    "op_id",
                    "operation id was accepted with different content",
                ))
            }
        }
        PriorOp::Unseen => Ok(MemberAdmission::Apply(Box::new(MemberTransaction {
            op_id,
            outcome: create_straight_member(command, existing, profiles, materials)?,
        }))),
    }
}

/// Everything one accepted `CreatePolybeam` produces for the layers and the host; the outcome
/// record is the straight member's.
pub type CreatePolybeamOutcome = CreateMemberOutcome;

/// Applies `CreatePolybeam` to an isolated draft in memory: argument admission, duplicate id,
/// the pinned profile (required) and material (optional) in that order, then the swept
/// geometry. Nothing is published.
pub fn create_polybeam(
    command: &CreatePolybeam,
    existing: &dyn Fn(&ElementId) -> bool,
    profiles: ProfileLookup<'_>,
    materials: MaterialLookup<'_>,
) -> Result<CreatePolybeamOutcome, CommandError> {
    command.validate_arguments()?;
    if existing(&command.new_id) {
        return Err(CommandError::new(
            ErrorCode::DuplicateId,
            "new_id",
            "element id is already owned",
        ));
    }
    let profile = profiles(&command.profile_digest)?;
    let material = command
        .material_digest
        .as_ref()
        .map(materials)
        .transpose()?;
    let footprint = Footprint::for_create_member(
        command.new_id,
        command.profile_digest,
        command.material_digest,
    )?;
    let authored = AuthoredMember::from_polybeam(command);
    let body = evaluate_member(&authored, profile)?;
    let quantities = member_quantities(&body, material)?;
    Ok(CreatePolybeamOutcome {
        fingerprint: command.content_fingerprint()?,
        authored,
        body,
        quantities,
        footprint,
    })
}

/// Prepare a circular-path member without writing external state.
pub fn create_curved_beam(
    curved: &crate::model::command::CreateCurvedBeam,
    existing: &dyn Fn(&ElementId) -> bool,
    profiles: ProfileLookup<'_>,
    materials: MaterialLookup<'_>,
) -> Result<CreatePolybeamOutcome, CommandError> {
    curved.validate_arguments()?;
    let command = &curved.member;
    if existing(&command.new_id) {
        return Err(CommandError::new(
            ErrorCode::DuplicateId,
            "new_id",
            "element id is already owned",
        ));
    }
    let profile = profiles(&command.profile_digest)?;
    let material = command
        .material_digest
        .as_ref()
        .map(materials)
        .transpose()?;
    let footprint = Footprint::for_create_member(
        command.new_id,
        command.profile_digest,
        command.material_digest,
    )?;
    let mut authored = AuthoredMember::from_polybeam(command);
    authored.curved = true;
    let body = evaluate_member(&authored, profile)?;
    let quantities = member_quantities(&body, material)?;
    Ok(CreatePolybeamOutcome {
        fingerprint: curved.content_fingerprint()?,
        authored,
        body,
        quantities,
        footprint,
    })
}

/// Admits one `CreatePolybeam`: the replay decision of [`admit_create_member`] with the P12
/// content fingerprint.
pub fn admit_create_polybeam(
    op_id: OpId,
    command: &CreatePolybeam,
    prior: PriorOp,
    existing: &dyn Fn(&ElementId) -> bool,
    profiles: ProfileLookup<'_>,
    materials: MaterialLookup<'_>,
) -> Result<MemberAdmission, CommandError> {
    match prior {
        PriorOp::Accepted { fingerprint } => {
            if command.content_fingerprint()? == fingerprint {
                Ok(MemberAdmission::Replay)
            } else {
                Err(CommandError::new(
                    ErrorCode::OpIdReuse,
                    "op_id",
                    "operation id was accepted with different content",
                ))
            }
        }
        PriorOp::Unseen => Ok(MemberAdmission::Apply(Box::new(MemberTransaction {
            op_id,
            outcome: create_polybeam(command, existing, profiles, materials)?,
        }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::command::no_materials;
    use crate::model::command::{SectionDepthPosition, SectionPlanePosition};
    use beamcraft_engine::footprint::{Group, Target};
    use beamcraft_model::digest::Sha256;

    fn digest(text: &[u8]) -> ContentDigest {
        Sha256::digest(text).unwrap()
    }

    fn command(profile: ContentDigest) -> CreateStraightMember {
        CreateStraightMember {
            new_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000007").unwrap(),
            kind: MemberKind::Beam,
            name: "Synthetic beam".into(),
            class: 0,
            axis_points_mm: [[0.0; 3], [6000.0, 0.0, 0.0]],
            profile_digest: profile,
            placement: Placement::IDENTITY,
            roll_rad: None,
            section_placement: None,
            material_digest: None,
        }
    }

    fn none(_: &ElementId) -> bool {
        false
    }

    fn rectangle(
        digest: &ContentDigest,
        known: ContentDigest,
    ) -> Result<ProfileInfo, CommandError> {
        if *digest == known {
            Ok(ProfileInfo::Rectangle {
                width_mm: 200.0,
                height_mm: 300.0,
                declared_area_mm2: None,
            })
        } else {
            no_profiles(digest)
        }
    }

    #[test]
    fn a_declared_section_area_beyond_one_percent_of_the_outline_is_a_warning() {
        use crate::model::definition::SectionProperties;
        use crate::model::section::{ParametricSection, SectionFamily};
        let spec = |area: Option<f64>| SectionProfileSpec {
            shape: SectionShape::Parametric(
                ParametricSection::new(SectionFamily::Chs, vec![114.0, 5.0]).unwrap(),
            ),
            section: SectionProperties {
                area_mm2: area,
                ..SectionProperties::default()
            },
        };
        // The tube is a ring: pi / 4 * (114^2 - 104^2). The warning compares with that exact
        // area, not with the polygon of the mesh.
        let ring = std::f64::consts::FRAC_PI_4 * (114.0 * 114.0 - 104.0 * 104.0);
        let polygon = section_outline_area_mm2(&spec(None).shape).unwrap();
        assert!((polygon - ring).abs() < 0.01 * ring, "{polygon} vs {ring}");
        let exact = spec(None).shape.exact_area_mm2();
        assert!((exact - ring).abs() <= 1e-9 * ring);
        assert_eq!(declared_section_area_warning(&spec(None)), None);
        assert_eq!(
            declared_section_area_warning(&spec(Some(ring.round()))),
            None
        );
        // A declared area that matches the (slightly larger) polygon but is further than one
        // percent from the exact area would be flagged; the exact area is the reference.
        for declared in [1.05 * ring, 0.95 * ring] {
            let warning = declared_section_area_warning(&spec(Some(declared))).unwrap();
            assert_eq!(warning.declared_mm2, declared);
            assert_eq!(warning.kernel_mm2, exact);
            assert!(warning.relative_difference > 0.03 && warning.threshold == 0.01);
        }
        assert_eq!(
            declared_section_area_warning(&spec(Some(exact * 1.0099))),
            None
        );
        assert!(declared_section_area_warning(&spec(Some(exact * 1.0101))).is_some());
    }

    #[test]
    fn a_nominal_sharp_declaration_is_checked_like_for_like() {
        use crate::model::section::{AreaConvention, ParametricSection, SectionFamily};
        // EN 10365 UPN 100 as published: h 100, b 50, s 6, t (mid-leg) 8.5, r 8.5, r1 4.5,
        // slope 0.08. The standard prints A = 1350 mm2, the sharp constant-flange nominal
        // h*s + 2*t*(b-s) = 1348 at its rounding; the exact area additionally carries the
        // fillet terms and is 1.3 percent above the printed value.
        let upn100 = SectionShape::Parametric(
            ParametricSection::new(
                SectionFamily::TaperedC,
                vec![100.0, 50.0, 6.0, 8.5, 8.5, 4.5, 0.08],
            )
            .unwrap(),
        );
        let exact = upn100.exact_area_mm2();
        let sharp = upn100.nominal_sharp_area_mm2().unwrap();
        assert!(((sharp - 1348.0).abs()) <= 0.5, "{sharp}");
        assert!((exact - sharp).abs() / sharp > 0.01, "{exact} vs {sharp}");
        let spec = |convention: AreaConvention, area: Option<f64>| SectionProfileSpec {
            shape: upn100.clone(),
            section: SectionProperties {
                area_mm2: area,
                area_convention: convention,
                ..SectionProperties::default()
            },
        };
        // The published row: silent against its own sharp reference, warned against the
        // exact one, so the convention decides the reference.
        assert_eq!(
            declared_section_area_warning(&spec(AreaConvention::NominalSharp, Some(1350.0))),
            None
        );
        let warned =
            declared_section_area_warning(&spec(AreaConvention::ExactFilleted, Some(1350.0)))
                .unwrap();
        assert_eq!(warned.kernel_mm2, exact);
        // Typo detection keeps full strength against the sharp reference.
        let warned =
            declared_section_area_warning(&spec(AreaConvention::NominalSharp, Some(1400.0)))
                .unwrap();
        assert_eq!(warned.kernel_mm2, sharp);
        assert!(warned.relative_difference > 0.03);
        // The exact convention stays silent at its own reference.
        assert_eq!(
            declared_section_area_warning(&spec(
                AreaConvention::ExactFilleted,
                Some((exact * 1.009).round())
            )),
            None
        );
    }

    #[test]
    fn the_nominal_sharp_convention_is_refused_where_it_has_no_reference() {
        use crate::model::section::{AreaConvention, ParametricSection, SectionFamily};
        let section = |shape: SectionShape| SectionProfileSpec {
            shape,
            section: SectionProperties {
                area_mm2: Some(1000.0),
                area_convention: AreaConvention::NominalSharp,
                ..SectionProperties::default()
            },
        };
        // A parallel-flange family and a custom outline carry no sharp nominal convention.
        let channel = SectionShape::Parametric(
            ParametricSection::new(SectionFamily::Channel, vec![200.0, 80.0, 6.0, 10.0, 10.0])
                .unwrap(),
        );
        let custom = SectionShape::Custom(CustomSection {
            outer: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 50.0], [0.0, 50.0]],
            cavities: Vec::new(),
        });
        for shape in [channel, custom] {
            let error = section(shape).validate().unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidArgument);
            assert_eq!(error.field, "area_convention");
        }
        // The tapered-flange families admit it: the reference exists.
        let upn100 = SectionShape::Parametric(
            ParametricSection::new(
                SectionFamily::TaperedC,
                vec![100.0, 50.0, 6.0, 8.5, 8.5, 4.5, 0.08],
            )
            .unwrap(),
        );
        assert!(section(upn100).validate().is_ok());
    }

    fn i_section(r: f64) -> SectionShape {
        use crate::model::section::{ParametricSection, SectionFamily};
        SectionShape::Parametric(
            ParametricSection::new(SectionFamily::IShape, vec![298.0, 149.0, 5.5, 8.0, r]).unwrap(),
        )
    }

    fn member_with(profile: ProfileInfo, density: Option<f64>, length: f64) -> CreateMemberOutcome {
        let digest = digest(b"profile");
        let lookup = |d: &ContentDigest| {
            if *d == digest {
                Ok(profile.clone())
            } else {
                no_profiles(d)
            }
        };
        let materials = |_: &ContentDigest| {
            Ok(MaterialInfo {
                density_kg_m3: density,
            })
        };
        let mut c = command(digest);
        c.axis_points_mm = [[0.0; 3], [length, 0.0, 0.0]];
        c.material_digest = Some(self::digest(b"steel"));
        create_straight_member(&c, &none, &lookup, &materials).unwrap()
    }

    #[test]
    fn the_straight_chord_is_the_member_frame_in_element_coordinates() {
        let profile = ProfileInfo::Rectangle {
            width_mm: 200.0,
            height_mm: 300.0,
            declared_area_mm2: None,
        };
        let close = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-12);
        // A beam along +X: the section's x is the engine's +Y and its y the world +Z; the
        // extrusion runs along the axis over its length.
        let authored = member_with(profile.clone(), None, 6000.0).authored;
        let chord = straight_chord(&authored, &profile).unwrap().unwrap();
        assert_eq!(chord.start_mm, [0.0; 3]);
        assert!(close(chord.axes[0], [0.0, 1.0, 0.0]));
        assert!(close(chord.axes[1], [0.0, 0.0, 1.0]));
        assert!(close(chord.axes[2], [1.0, 0.0, 0.0]));
        assert!((chord.axis_length_mm - 6000.0).abs() < 1e-9);
        // A roll turns the section about the axis and leaves the axis where it is.
        let mut rolled = member_with(profile.clone(), None, 6000.0).authored;
        rolled.roll_rad = Some(core::f64::consts::FRAC_PI_2);
        let chord = straight_chord(&rolled, &profile).unwrap().unwrap();
        assert!(close(chord.axes[0], [0.0, 0.0, 1.0]));
        assert!(close(chord.axes[1], [0.0, -1.0, 0.0]));
        assert!(close(chord.axes[2], [1.0, 0.0, 0.0]));
        // A curved member has no straight chord.
        rolled.curved = true;
        assert!(straight_chord(&rolled, &profile).unwrap().is_none());
    }

    #[test]
    fn the_exact_area_replaces_the_polygon_and_the_old_value_overstated() {
        let exact = 3935.0 + (4.0 - core::f64::consts::PI) * 169.0;
        let out = member_with(
            ProfileInfo::Section {
                shape: i_section(13.0),
                declared_area_mm2: None,
            },
            Some(7850.0),
            6000.0,
        );
        let q = out.quantities;
        assert_eq!(q.area_source, Some(AreaSource::Computed));
        assert!((q.section_area_mm2.unwrap() - exact).abs() <= 1e-9 * exact);
        assert!((q.volume_mm3 - exact * 6000.0).abs() <= 1e-9 * exact * 6000.0);
        let mass = q.mass_kg.unwrap();
        assert!((mass - 192.168).abs() < 0.01, "{mass}");
        // Without operations gross and net are one value.
        assert_eq!(q.volume_gross_mm3, q.volume_mm3);
        assert_eq!(q.mass_gross_kg, q.mass_kg);
        assert_eq!(q.removed_volume_mm3, 0.0);
        // The mesh keeps the detailed polygon: its volume overstates the exact one (the old
        // quantity, 192.58 kg), by less than the arc bound of four fillets.
        let mesh = out.body.solid.volume_mm3();
        assert!(mesh > q.volume_mm3);
        assert!((mesh - q.volume_mm3) / q.volume_mm3 < 0.0025);
        let old_mass = mesh * 7850.0 / 1e9;
        assert!((old_mass - 192.58).abs() < 0.02, "{old_mass}");
    }

    #[test]
    fn a_declared_catalogue_area_wins_over_the_computed_one() {
        let out = member_with(
            ProfileInfo::Section {
                shape: i_section(13.0),
                declared_area_mm2: Some(4080.0),
            },
            Some(7850.0),
            6000.0,
        );
        let q = out.quantities;
        assert_eq!(q.area_source, Some(AreaSource::Catalogue));
        assert_eq!(q.section_area_mm2, Some(4080.0));
        assert_eq!(q.volume_mm3, 4080.0 * 6000.0);
        assert!((q.mass_kg.unwrap() - 192.168).abs() < 0.001);
        // A hostile declared area from a committed definition is refused, never used.
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e30] {
            let lookup = |_: &ContentDigest| {
                Ok(ProfileInfo::Section {
                    shape: i_section(13.0),
                    declared_area_mm2: Some(bad),
                })
            };
            assert!(
                create_straight_member(&command(digest(b"p")), &none, &lookup, &no_materials)
                    .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_rectangle_is_width_times_height_unless_an_area_is_declared() {
        let computed = member_with(
            ProfileInfo::Rectangle {
                width_mm: 200.0,
                height_mm: 300.0,
                declared_area_mm2: None,
            },
            Some(7850.0),
            6000.0,
        );
        assert_eq!(computed.quantities.area_source, Some(AreaSource::Computed));
        assert_eq!(computed.quantities.section_area_mm2, Some(60_000.0));
        assert_eq!(computed.quantities.volume_mm3, 360_000_000.0);
        let declared = member_with(
            ProfileInfo::Rectangle {
                width_mm: 200.0,
                height_mm: 300.0,
                declared_area_mm2: Some(60_030.0),
            },
            Some(7850.0),
            6000.0,
        );
        assert_eq!(declared.quantities.area_source, Some(AreaSource::Catalogue));
        assert_eq!(declared.quantities.volume_mm3, 60_030.0 * 6000.0);
    }

    #[test]
    fn a_rectangle_refuses_a_declared_area_that_disagrees_with_width_times_height() {
        for declared in [1.0, 59_000.0, 61_000.0, 1e9] {
            let lookup = |_: &ContentDigest| {
                Ok(ProfileInfo::Rectangle {
                    width_mm: 200.0,
                    height_mm: 300.0,
                    declared_area_mm2: Some(declared),
                })
            };
            let error =
                create_straight_member(&command(digest(b"p")), &none, &lookup, &no_materials)
                    .unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{declared}");
        }
        // Within 0.1 percent it is accepted (the catalogue value wins).
        let lookup = |_: &ContentDigest| {
            Ok(ProfileInfo::Rectangle {
                width_mm: 200.0,
                height_mm: 300.0,
                declared_area_mm2: Some(60_030.0),
            })
        };
        assert!(
            create_straight_member(&command(digest(b"p")), &none, &lookup, &no_materials).is_ok()
        );
    }

    #[test]
    fn a_custom_outline_uses_its_shoelace_area() {
        use crate::model::section::CustomSection;
        let out = member_with(
            ProfileInfo::Section {
                shape: SectionShape::Custom(CustomSection {
                    outer: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
                    cavities: vec![vec![[40.0, 40.0], [40.0, 60.0], [60.0, 60.0], [60.0, 40.0]]],
                }),
                declared_area_mm2: None,
            },
            None,
            1000.0,
        );
        assert_eq!(out.quantities.section_area_mm2, Some(9_600.0));
        assert_eq!(out.quantities.volume_mm3, 9_600_000.0);
        assert_eq!(out.quantities.mass_kg, None);
    }

    #[test]
    fn a_section_family_beam_is_the_kernel_detailed_outline_extruded() {
        use crate::model::section::{ParametricSection, SectionFamily};
        let profile = digest(b"i-shape 300");
        let shape = SectionShape::Parametric(
            ParametricSection::new(SectionFamily::IShape, vec![300.0, 150.0, 7.0, 10.0, 15.0])
                .unwrap(),
        );
        let lookup = |d: &ContentDigest| {
            if *d == profile {
                Ok(ProfileInfo::Section {
                    shape: shape.clone(),
                    declared_area_mm2: None,
                })
            } else {
                no_profiles(d)
            }
        };
        let out = create_straight_member(&command(profile), &none, &lookup, &no_materials).unwrap();
        assert_eq!((out.body.width_mm, out.body.height_mm), (150.0, 300.0));
        assert_eq!(out.body.algorithm, SECTION_VOLUME_ALGORITHM);
        assert!(out.body.solid.vertices().len() > 8);
        // Area of the sharp I plus four root fillets, exactly; the mesh is only close to it.
        let area =
            2.0 * 150.0 * 10.0 + 280.0 * 7.0 + 4.0 * (1.0 - core::f64::consts::FRAC_PI_4) * 225.0;
        assert!((out.body.volume_mm3 / 6000.0 - area).abs() <= 1e-9 * area);
        assert!((out.body.solid.volume_mm3() / 6000.0 - area).abs() < 25.0);
        assert_eq!(out.quantities.volume_mm3, out.body.volume_mm3);
        // A bad committed definition is refused by the same admission as a command.
        let bad = |d: &ContentDigest| {
            let _ = d;
            Ok(ProfileInfo::Section {
                shape: SectionShape::Parametric(
                    ParametricSection::new(
                        SectionFamily::IShape,
                        vec![300.0, 150.0, 7.0, 200.0, 15.0],
                    )
                    .unwrap(),
                ),
                declared_area_mm2: None,
            })
        };
        assert_eq!(
            create_straight_member(&command(profile), &none, &bad, &no_materials)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn a_beam_gets_its_volume_from_the_pinned_section_and_the_axis() {
        let profile = digest(b"rectangle 200x300");
        let lookup = |d: &ContentDigest| rectangle(d, profile);
        let out = create_straight_member(&command(profile), &none, &lookup, &no_materials).unwrap();
        // 200 x 300 mm section along a 6000 mm axis: 360,000,000 mm3 = 0.36 m3.
        assert_eq!(out.quantities.volume_mm3, 360_000_000.0);
        assert!((out.quantities.volume_m3 - 0.36).abs() <= 1e-12);
        assert_eq!(
            out.quantities.mass_status,
            crate::engine::command::QuantityStatus::Unknown
        );
        assert_eq!(out.quantities.algorithm, MEMBER_VOLUME_ALGORITHM);
        assert_eq!(out.authored.to_command(), Some(command(profile)));
        assert_eq!(out.body.width_mm, 200.0);
        assert!(out.footprint.reads().iter().any(|e| {
            e.target == Target::Definition(profile) && e.group == Group::Relationship
        }));
    }

    #[test]
    fn a_plane_cut_trims_a_member_of_any_section() {
        use crate::model::command::KeepSide;
        use crate::model::section::{ParametricSection, SectionFamily};
        use beamcraft_model::id::OpId;
        let profile = ProfileInfo::Rectangle {
            width_mm: 200.0,
            height_mm: 300.0,
            declared_area_mm2: None,
        };
        let record = |point: [f64; 3]| CutRecord {
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000c7").unwrap(),
            ordinal: 0,
            point_mm: point,
            normal: [1.0, 0.0, 0.0],
            keep: KeepSide::Negative,
        };
        let authored = AuthoredMember {
            curved: false,
            id: ElementId::parse("019a7bf0-0000-7000-8000-000000000007").unwrap(),
            kind: MemberKind::Beam,
            name: "Cut beam".into(),
            axis_points_mm: vec![[0.0; 3], [6000.0, 0.0, 0.0]],
            follow: None,
            profile: digest(b"profile"),
            roll_rad: None,
            section_placement: None,
            placement: Placement::IDENTITY,
            material: None,
            class: 0,
            cuts: vec![record([3000.0, 0.0, 0.0])],
            hole_records: Vec::new(),
        };
        let body = evaluate_member(&authored, profile.clone()).unwrap();
        // The kept half is 3000 mm long: 3000 * 200 * 300 = 180,000,000 mm3 = 0.18 m3; the cut
        // result replaces the P-Mass `area x length` volume with the certified cut volume.
        let quantities = member_quantities(&body, None).unwrap();
        assert!((quantities.volume_mm3 - 180_000_000.0).abs() <= 1e-6);
        assert_eq!(quantities.algorithm, CUT_VOLUME_ALGORITHM);
        // A cut section member is the certified cut of the detailed outline, about half of it.
        let shape = SectionShape::Parametric(
            ParametricSection::new(SectionFamily::IShape, vec![300.0, 150.0, 7.0, 10.0, 15.0])
                .unwrap(),
        );
        let uncut = evaluate_member(
            &AuthoredMember {
                cuts: Vec::new(),
                ..authored.clone()
            },
            ProfileInfo::Section {
                shape: shape.clone(),
                declared_area_mm2: None,
            },
        )
        .unwrap();
        let cut = evaluate_member(
            &authored,
            ProfileInfo::Section {
                shape,
                declared_area_mm2: None,
            },
        )
        .unwrap();
        assert_eq!(cut.algorithm, CUT_VOLUME_ALGORITHM);
        // The uncut quantity is the P-Mass exact-area volume; the cut quantity is the certified
        // volume of the polygon mesh, whose arc approximation (sagitta at most max(0.25 mm,
        // 0.5% r)) moves the section area by tens of mm2 (~35 000 mm3 per half here).
        assert!(
            (cut.volume_mm3 - uncut.volume_mm3 / 2.0).abs() <= 50_000.0,
            "cut {} vs uncut/2 {}",
            cut.volume_mm3,
            uncut.volume_mm3 / 2.0
        );
        // A plane that misses the member entirely refuses the evaluation.
        let missing = AuthoredMember {
            cuts: vec![record([9000.0, 0.0, 0.0])],
            ..authored.clone()
        };
        assert_eq!(
            evaluate_member(&missing, profile).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn a_pinned_material_with_density_gives_the_mass() {
        let profile = digest(b"rectangle 200x300");
        let steel = digest(b"steel");
        let profiles = |d: &ContentDigest| rectangle(d, profile);
        let materials = |d: &ContentDigest| {
            if *d == steel {
                Ok(MaterialInfo {
                    density_kg_m3: Some(7850.0),
                })
            } else {
                no_materials(d)
            }
        };
        let mut c = command(profile);
        c.material_digest = Some(steel);
        let out = create_straight_member(&c, &none, &profiles, &materials).unwrap();
        // 0.36 m3 * 7850 kg/m3 = 2826 kg.
        assert!((out.quantities.mass_kg.unwrap() - 2826.0).abs() <= 1e-9);
    }

    #[test]
    fn the_profile_is_required_and_resolved_before_geometry() {
        let profile = digest(b"rectangle 200x300");
        let lookup = |d: &ContentDigest| rectangle(d, profile);
        let mut c = command(digest(b"absent"));
        let code = |c: &CreateStraightMember| {
            create_straight_member(c, &none, &lookup, &no_materials)
                .unwrap_err()
                .code
        };
        assert_eq!(code(&c), ErrorCode::NotFound);
        c.axis_points_mm[1] = [0.0; 3];
        assert_eq!(code(&c), ErrorCode::NotFound);
        c.profile_digest = profile;
        assert_eq!(code(&c), ErrorCode::InvalidArgument); // zero axis, F04 section 3 (G-03)
        let mut c = command(profile);
        c.material_digest = Some(digest(b"absent material"));
        assert_eq!(code(&c), ErrorCode::NotFound);
    }

    #[test]
    fn a_rigid_member_rotation_keeps_the_local_mesh_and_quantities() {
        let profile = digest(b"rectangle 200x300");
        let lookup = |d: &ContentDigest| rectangle(d, profile);
        let mut c = command(profile);
        let s = core::f64::consts::FRAC_1_SQRT_2;
        c.placement.orientation_xyzw = [0.0, 0.0, s, s];
        c.placement.translation_mm = [-50.0, 70.0, 1000.0];
        let rotated = create_straight_member(&c, &none, &lookup, &no_materials).unwrap();
        let identity = create_straight_member(
            &CreateStraightMember {
                placement: beamcraft_model::command::Placement::IDENTITY,
                ..c.clone()
            },
            &none,
            &lookup,
            &no_materials,
        )
        .unwrap();
        // Quantities and the analytic dimensions are invariant under a rigid rotation.
        assert_eq!(rotated.quantities, identity.quantities);
        assert_eq!(rotated.body.axis_length_mm, identity.body.axis_length_mm);
        assert_eq!(rotated.body.volume_mm3, identity.body.volume_mm3);
        assert_eq!(
            rotated.body.section_area_mm2,
            identity.body.section_area_mm2
        );
        assert_eq!(rotated.body.solid, identity.body.solid);
        // `q` and `-q` are the same rotation, and x = y = z = 0 keeps the mesh bytes.
        let mut flip = c.clone();
        flip.placement.orientation_xyzw = [0.0, 0.0, 0.0, -1.0];
        let flipped = create_straight_member(&flip, &none, &lookup, &no_materials).unwrap();
        assert_eq!(flipped.body.solid, identity.body.solid);

        // The remaining assertions in this regression concern the existing refusal order.
        let c = command(profile);
        let taken = |id: &ElementId| *id == c.new_id;
        assert_eq!(
            create_straight_member(&c, &taken, &lookup, &no_materials)
                .unwrap_err()
                .code,
            ErrorCode::DuplicateId
        );
        // A committed definition is untrusted: a profile outside the F04 caps never evaluates.
        for (w, h, expected) in [
            (0.0, 300.0, ErrorCode::InvalidArgument),
            (f64::NAN, 300.0, ErrorCode::NonFiniteNumber),
            (200.0, 2e6, ErrorCode::LimitExceeded),
        ] {
            let authored = AuthoredMember::from_command(&command(profile));
            let error = evaluate_member(
                &authored,
                ProfileInfo::Rectangle {
                    width_mm: w,
                    height_mm: h,
                    declared_area_mm2: None,
                },
            )
            .unwrap_err();
            assert_eq!(error.code, expected, "{w} x {h}");
        }
        // The same for a committed member's section placement: `evaluate_member` runs without
        // the model admission, so the kernel's own cap refusal is the only guard here.
        let mut authored = AuthoredMember::from_command(&command(profile));
        authored.section_placement = Some(SectionPlacement {
            end_offset_mm: 2_000_000.0,
            ..SectionPlacement::default()
        });
        let error = evaluate_member(
            &authored,
            ProfileInfo::Rectangle {
                width_mm: 200.0,
                height_mm: 300.0,
                declared_area_mm2: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(error.field, "section_placement");
    }

    #[test]
    fn a_section_placement_moves_the_body_and_changes_the_volume() {
        let profile = digest(b"rectangle 200x300");
        let lookup = |d: &ContentDigest| rectangle(d, profile);
        // Left and front: the box occupies -X_m..0 and -Y_m..0 over a beam along +X, i.e. the
        // world -Y and -Z directions of the default frame.
        let mut shifted = command(profile);
        shifted.axis_points_mm = [[0.0; 3], [6000.0, 0.0, 0.0]];
        shifted.section_placement = Some(SectionPlacement {
            plane: SectionPlanePosition::Left,
            depth: SectionDepthPosition::Front,
            ..SectionPlacement::default()
        });
        let out = create_straight_member(&shifted, &none, &lookup, &no_materials).unwrap();
        // Volume is unchanged by a pure shift.
        assert_eq!(out.quantities.volume_mm3, 360_000_000.0);
        let vertices = out.body.solid.vertices();
        let (y_lo, y_hi, z_lo, z_hi) = vertices.iter().fold(
            (f64::MAX, f64::MIN, f64::MAX, f64::MIN),
            |(ylo, yhi, zlo, zhi), p| (ylo.min(p[1]), yhi.max(p[1]), zlo.min(p[2]), zhi.max(p[2])),
        );
        assert_eq!((y_lo, y_hi), (-200.0, 0.0));
        assert_eq!((z_lo, z_hi), (-300.0, 0.0));
        // The default command keeps the centred body.
        let plain =
            create_straight_member(&command(profile), &none, &lookup, &no_materials).unwrap();
        assert_eq!(plain.body.solid.vertices()[0][1], -100.0);
        assert_eq!(plain.body.solid.vertices()[0][2], -150.0);
        // End offsets stretch the solid past the axis and its volume follows the length.
        let mut extended = command(profile);
        extended.axis_points_mm = [[0.0; 3], [6000.0, 0.0, 0.0]];
        extended.section_placement = Some(SectionPlacement {
            start_offset_mm: -100.0,
            end_offset_mm: 100.0,
            ..SectionPlacement::default()
        });
        let out = create_straight_member(&extended, &none, &lookup, &no_materials).unwrap();
        assert_eq!(out.quantities.volume_mm3, 200.0 * 300.0 * 6200.0);
        assert_eq!(out.body.axis_length_mm, 6200.0);
        // A placement that consumes the whole axis is refused by the kernel.
        let mut consumed = command(profile);
        consumed.section_placement = Some(SectionPlacement {
            end_offset_mm: -6000.0,
            ..SectionPlacement::default()
        });
        let error = create_straight_member(&consumed, &none, &lookup, &no_materials).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert_eq!(error.field, "section_placement");
    }

    #[test]
    fn replay_and_reuse_follow_the_ledger() {
        let profile = digest(b"rectangle 200x300");
        let lookup = |d: &ContentDigest| rectangle(d, profile);
        let op = OpId::parse("019a7bf0-0000-7000-8000-000000000004").unwrap();
        let accepted = PriorOp::Accepted {
            fingerprint: command(profile).content_fingerprint().unwrap(),
        };
        assert_eq!(
            admit_create_member(
                op,
                &command(profile),
                accepted,
                &none,
                &lookup,
                &no_materials
            )
            .unwrap(),
            MemberAdmission::Replay
        );
        let mut changed = command(profile);
        changed.axis_points_mm[1][0] = 5000.0;
        assert_eq!(
            admit_create_member(op, &changed, accepted, &none, &lookup, &no_materials)
                .unwrap_err()
                .code,
            ErrorCode::OpIdReuse
        );
        assert!(matches!(
            admit_create_member(
                op,
                &command(profile),
                PriorOp::Unseen,
                &none,
                &lookup,
                &no_materials
            )
            .unwrap(),
            MemberAdmission::Apply(_)
        ));
    }

    fn polybeam_command(profile: ContentDigest) -> CreatePolybeam {
        CreatePolybeam {
            new_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000017").unwrap(),
            kind: MemberKind::Beam,
            name: "L polybeam".into(),
            class: 0,
            // An L: a 3000 mm leg, a right-angle mitre, a 4000 mm leg.
            path_points_mm: vec![[0.0; 3], [3000.0, 0.0, 0.0], [3000.0, 4000.0, 0.0]],
            profile_digest: profile,
            placement: Placement::IDENTITY,
            material_digest: None,
        }
    }

    fn polybeam_with(profile: ProfileInfo, density: Option<f64>) -> CreateMemberOutcome {
        let digest = digest(b"profile");
        let lookup = |d: &ContentDigest| {
            if *d == digest {
                Ok(profile.clone())
            } else {
                no_profiles(d)
            }
        };
        let materials = |_: &ContentDigest| {
            Ok(MaterialInfo {
                density_kg_m3: density,
            })
        };
        let mut c = polybeam_command(digest);
        c.material_digest = Some(self::digest(b"steel"));
        create_polybeam(&c, &none, &lookup, &materials).unwrap()
    }

    #[test]
    fn a_polybeam_volume_is_area_times_path_length_across_the_mitre() {
        // P12 acceptance: the section is constant along the path and the mitre drops out of the
        // volume (G12 corollary 1). 200 x 300 over 3000 + 4000 mm.
        let area = 200.0 * 300.0;
        let length = 7000.0;
        let out = polybeam_with(
            ProfileInfo::Rectangle {
                width_mm: 200.0,
                height_mm: 300.0,
                declared_area_mm2: None,
            },
            Some(7850.0),
        );
        assert_eq!(out.body.algorithm, POLYBEAM_VOLUME_ALGORITHM);
        assert_eq!(out.body.axis_length_mm, length);
        assert!((out.body.volume_mm3 - area * length).abs() <= 1e-9 * area * length);
        assert_eq!(out.quantities.volume_mm3, out.body.volume_mm3);
        // The certified mesh agrees with the analytic mitre volume to the seal slack.
        let mesh = out.body.solid.volume_mm3();
        assert!(
            (mesh - area * length).abs() <= 1e-6 * area * length,
            "{mesh}"
        );
        assert_eq!(out.quantities.mass_kg, Some(area * length * 7850.0 / 1e9));
        // A straight member does not masquerade as a polybeam, and the command round-trips.
        let straight = AuthoredMember::from_command(&command(digest(b"profile")));
        assert!(straight.to_polybeam_command().is_none());
        assert_eq!(straight.to_command(), Some(command(digest(b"profile"))));
        assert!(out.authored.to_command().is_none());
        let mut same = polybeam_command(out.authored.profile);
        same.material_digest = Some(self::digest(b"steel"));
        assert_eq!(out.authored.to_polybeam_command().unwrap(), same);
    }

    #[test]
    fn a_polybeam_of_a_section_family_sweeps_its_detailed_outline() {
        let out = polybeam_with(
            ProfileInfo::Section {
                shape: i_section(13.0),
                declared_area_mm2: None,
            },
            Some(7850.0),
        );
        let exact = 3935.0 + (4.0 - core::f64::consts::PI) * 169.0;
        let (width_mm, height_mm) = i_section(13.0).extent_mm();
        assert_eq!(
            (out.body.width_mm, out.body.height_mm),
            (width_mm, height_mm)
        );
        assert!((out.body.volume_mm3 - exact * 7000.0).abs() <= 1e-9 * exact * 7000.0);
        // The mesh is the polygon outline (fillet chords overstate the exact area), but the
        // mitre fraction cancels over the centred section: the mesh volume is the polygon area
        // times the path length, within the polygon bound of the straight member.
        let mesh = out.body.solid.volume_mm3();
        assert!(mesh > out.body.volume_mm3, "{mesh}");
        assert!(
            (mesh - out.body.volume_mm3) / out.body.volume_mm3 < 0.0025,
            "{mesh}"
        );
    }

    #[test]
    fn a_polybeam_refuses_a_bad_path_or_profile_and_replays_by_content() {
        let profile = digest(b"rectangle 200x300");
        let lookup = |d: &ContentDigest| rectangle(d, profile);
        // A zero-length chord is the kernel's refusal, not an argument check.
        let mut c = polybeam_command(profile);
        c.path_points_mm = vec![[0.0; 3], [3000.0, 0.0, 0.0], [3000.0, 0.0, 0.0]];
        assert_eq!(
            create_polybeam(&c, &none, &lookup, &no_materials)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // An absent profile is `NOT_FOUND` before any geometry.
        let c = polybeam_command(digest(b"absent"));
        assert_eq!(
            create_polybeam(&c, &none, &lookup, &no_materials)
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        // Replay follows the P12 content fingerprint.
        let op = OpId::parse("019a7bf0-0000-7000-8000-000000000004").unwrap();
        let accepted = PriorOp::Accepted {
            fingerprint: polybeam_command(profile).content_fingerprint().unwrap(),
        };
        assert_eq!(
            admit_create_polybeam(
                op,
                &polybeam_command(profile),
                accepted,
                &none,
                &lookup,
                &no_materials
            )
            .unwrap(),
            MemberAdmission::Replay
        );
        let mut changed = polybeam_command(profile);
        changed.path_points_mm[1][1] = 1000.0;
        assert_eq!(
            admit_create_polybeam(op, &changed, accepted, &none, &lookup, &no_materials)
                .unwrap_err()
                .code,
            ErrorCode::OpIdReuse
        );
    }

    #[test]
    fn a_polybeam_cut_is_the_certified_replay_volume() {
        use crate::model::command::KeepSide;
        let profile = ProfileInfo::Rectangle {
            width_mm: 200.0,
            height_mm: 300.0,
            declared_area_mm2: None,
        };
        let mut authored = AuthoredMember::from_polybeam(&polybeam_command(digest(b"profile")));
        authored.cuts = vec![CutRecord {
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000c7").unwrap(),
            ordinal: 0,
            point_mm: [4000.0, 1000.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            keep: KeepSide::Negative,
        }];
        let body = evaluate_member(&authored, profile).unwrap();
        // The plane keeps the first leg and a 1000 mm stub of the second: the certified replay
        // volume replaces the analytic `area x path length`.
        assert_eq!(body.algorithm, CUT_VOLUME_ALGORITHM);
        let analytic = 200.0 * 300.0 * 4000.0;
        assert!(
            (body.volume_mm3 - analytic).abs() <= 1e-6 * analytic,
            "{}",
            body.volume_mm3
        );
    }
    #[test]
    fn curved_member_retains_true_length_and_bounds_mesh_approximation() {
        let profile = digest(b"p13-section");
        let mut command = polybeam_command(profile);
        command.path_points_mm = vec![[1000., 0., 0.], [0., 1000., 0.], [-1000., 0., 0.]];
        let curved = crate::model::command::CreateCurvedBeam {
            member: command.clone(),
        };
        assert_ne!(
            curved.content_fingerprint().unwrap(),
            command.content_fingerprint().unwrap()
        );
        let lookup = |_: &ContentDigest| {
            Ok(ProfileInfo::Rectangle {
                width_mm: 20.,
                height_mm: 30.,
                declared_area_mm2: None,
            })
        };
        let out = create_curved_beam(&curved, &none, &lookup, &no_materials).unwrap();
        let analytic_length = std::f64::consts::PI * 1000.;
        assert!((out.body.axis_length_mm - analytic_length).abs() < 1e-9);
        assert!(out.body.arc_deviation_mm.unwrap() <= 0.1);
        let true_volume = 600. * analytic_length;
        assert!((out.body.volume_mm3 - true_volume).abs() < 1e-8);
        assert_eq!(out.body.volume_mm3, 600. * out.body.axis_length_mm);
        assert!(
            (out.body.solid.volume_mm3() - true_volume).abs() < 600. * std::f64::consts::PI * 0.1
        );
        assert!(out.authored.to_polybeam_command().is_none());
        let mut polygonal = out.authored.clone();
        polygonal.curved = false;
        assert_ne!(
            crate::engine::quantity::member_gross_signature(
                &out.authored,
                &out.body.profile,
                CUT_VOLUME_ALGORITHM
            ),
            crate::engine::quantity::member_gross_signature(
                &polygonal,
                &out.body.profile,
                CUT_VOLUME_ALGORITHM
            )
        );
        let mut cache = crate::engine::committed::BodyCache::new();
        let arc = cache
            .member(&out.authored, lookup(&profile).unwrap())
            .unwrap();
        let poly = cache.member(&polygonal, lookup(&profile).unwrap()).unwrap();
        assert_ne!(arc.solid.digest(), poly.solid.digest());
    }
    #[test]
    fn radius_arc_resolution_checks_plane_radius_and_coordinates() {
        let points =
            arc_from_radius([1000., 0., 0.], [-1000., 0., 0.], 1000., [0., 0., 1.]).unwrap();
        assert_eq!(
            points,
            [[1000., 0., 0.], [0., -1000., 0.], [-1000., 0., 0.]]
        );
        for (radius, normal) in [
            (999., [0., 0., 1.]),
            (1000., [1., 0., 0.]),
            (1000., [0.; 3]),
            (-1., [0., 0., 1.]),
            (f64::NAN, [0., 0., 1.]),
            (1e7, [0., 0., 1.]),
        ] {
            assert!(arc_from_radius([1000., 0., 0.], [-1000., 0., 0.], radius, normal).is_err());
        }
        assert!(arc_from_radius([0.; 3], [0.; 3], 1., [0., 0., 1.]).is_err());
    }
}
