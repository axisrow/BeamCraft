// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A05 bolt groups: the engine's decision on `CreateBolt` (domain vocabulary sections 2.3 and
//! 5.1), following the A06 weld pattern.
//!
//! A bolt group is a `connection` element whose one `connects` record names exactly two distinct
//! parts, the main part first. The engine never touches USD: the adapter reads the kinds of the
//! model's elements into the same [`crate::engine::weld::Parts`] index a weld uses, and the decision
//! here is pure,
//! bounded and deterministic. The layer engine re-checks the structural rules on the authored
//! candidate, so a defect in either place fails closed.
//!
//! Rules: the identity is free (`DUPLICATE_ID`); both parts exist (`NOT_FOUND`) and are plates,
//! beams or columns (`DV-REL-003`, `INVALID_ARGUMENT`); they are distinct and not the group
//! itself (`DV-REL-006`, `DV-REL-007`, admitted by the command). An assembly target is refused as
//! unsupported, as for a weld. Beyond the weld rules, every bolt position
//! `origin + direction * (pitch * i)` must lie within the world bounds of both parts: the
//! adapter supplies conservative bounds and this module checks them; it never proves a real face
//! intersection (see the A05 design note).
//!
//! A14.3 extends the same pattern to the placed groups of the bolt amendment: a group is two
//! points, a reference plane with rotation, position values, offsets and spacings over a pinned
//! fastener definition. The placement decision ([`place_bolt_group`]) is pure and bounded; the
//! reachability of a part stays a conservative box test like A05's, while the grip — the shank
//! length that decides the bolt length — is read face-exactly from the parts' committed solids
//! (the world triangles the adapter supplies), exact under any placement rotation (issue 519
//! defect B): a rotated part no longer inflates the requirement past every real library length.
//! A14.4 adds the hole decision ([`generate_holes`]): with `hole_mode = generate` every
//! connected plate takes one ordinary A04 hole record per crossing fastener, owned by the
//! group; member parts are skipped there and decided by [`generate_member_holes`], which
//! writes the same records on connected members (the F06 member-hole amendment section 3),
//! each bound to the stack its fastener crosses. `hole_mode = none` writes no part.

use crate::model::command::{
    BoltGroupInputs, BoltLength, BoltSpacing, CreateBolt, CreateBoltGroup, UpdateBoltGroup,
    slotted_hole_polygon,
};
use crate::model::fastener::{FastenerKind, FastenerSpec, HoleMode};
use beamcraft_engine::footprint::Footprint;
use beamcraft_geom::tolerance::ABSOLUTE_FLOOR_MM;
use beamcraft_geom::tolerance::DIMENSION_CAP_MM;
use beamcraft_model::command::CommandError;
use beamcraft_model::command::Placement;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use std::collections::{BTreeMap, BTreeSet};

/// Conservative world bounds of one part: componentwise minimum, then maximum, both inclusive.
pub type Bounds = [[f64; 3]; 2];

/// World-space triangles of one part's committed solid: the face-exact geometry the grip reads
/// (issue 519 defect B). The adapter derives them from the part's stored scene mesh turned by
/// its placement; a part without an entry grips per its conservative box instead.
pub type Faces = Vec<[[f64; 3]; 3]>;

/// The sin of the angle between the plane normal and the row below which the normal counts as
/// parallel to the row (bolt amendment section 4: parallel is `INVALID_ARGUMENT`).
const PARALLEL_FLOOR: f64 = 1e-6;

/// One component of the shank axis below which it counts as parallel to the slab pair.
const SLAB_PARALLEL: f64 = 1e-12;

/// The orthonormal frame of one group: the row `x`, the plane axis `y` and the shank axis `z`.
/// A group's unit axes `(x, y, z)`: along the row, across it, along the shank.
pub type Frame = ([f64; 3], [f64; 3], [f64; 3]);

impl crate::engine::weld::Parts {
    /// Decides a bolt group creation and returns its footprint. Errors leave nothing applied.
    ///
    /// `bounds` gives the world box of every part the adapter knows. A supported part without
    /// bounds, or any bolt position outside one of the two boxes, refuses the group as
    /// `INVALID_ARGUMENT`: a bolt must lie on both joined parts.
    pub fn create_bolt(
        &self,
        command: &CreateBolt,
        bounds: &BTreeMap<ElementId, Bounds>,
    ) -> Result<Footprint, CommandError> {
        command.validate_arguments()?;
        if self.kinds.contains_key(&command.new_id) {
            return Err(CommandError::new(
                ErrorCode::DuplicateId,
                "new_id",
                "the identity is already in use",
            ));
        }
        for (id, field) in [
            (&command.main_id, "main_id"),
            (&command.secondary_id, "secondary_id"),
        ] {
            match self.kind(id) {
                None => {
                    return Err(CommandError::new(
                        ErrorCode::NotFound,
                        field,
                        "the part is not in the head revision",
                    ));
                }
                Some(crate::engine::weld::PartKind::Part) => {}
                Some(crate::engine::weld::PartKind::Assembly) => {
                    return Err(CommandError::new(
                        ErrorCode::UnsupportedGeometry,
                        field,
                        "a bolt group joins plates, beams or columns, not assemblies",
                    ));
                }
                Some(crate::engine::weld::PartKind::Other) => {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        field,
                        "a bolt group joins plates, beams or columns",
                    ));
                }
            }
        }
        let bolt = &command.bolt;
        let [dx, dy, dz] = bolt.direction_mm;
        let [ox, oy, oz] = bolt.origin_mm;
        for i in 0..bolt.count {
            let t = bolt.pitch_mm * i as f64;
            let [x, y, z] = [ox + dx * t, oy + dy * t, oz + dz * t];
            let on = |part: &ElementId| match bounds.get(part) {
                Some([[xmin, ymin, zmin], [xmax, ymax, zmax]]) => {
                    x >= *xmin && x <= *xmax && y >= *ymin && y <= *ymax && z >= *zmin && z <= *zmax
                }
                None => false,
            };
            if !on(&command.main_id) || !on(&command.secondary_id) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "origin_mm",
                    "the bolt group does not lie on both parts",
                ));
            }
        }
        Footprint::for_bolt(command.new_id, [command.main_id, command.secondary_id])
    }
}

/// The row geometry of one bolt group (A14.3): the frame, every fastener bearing point and the
/// authoritative spacings — everything the group's inputs alone decide, before the parts decide
/// the reachability and the length. Carried whole by [`BoltGroupPlaced`] and re-derived from the
/// inputs alone by [`preview_row`], which is what a tool preview draws.
#[derive(Debug, Clone, PartialEq)]
pub struct BoltRow {
    /// Unit axis along the row, from `point1` towards `point2`.
    pub x: [f64; 3],
    /// Unit plane axis at zero rotation (`y = z × x`), slid by `on_plane`.
    pub y: [f64; 3],
    /// Unit shank axis at zero rotation, turned by the rotation about `x`.
    pub z: [f64; 3],
    /// Bearing point of every fastener, in group order.
    pub bearings_mm: Vec<[f64; 3]>,
    /// The expanded spacings the group stores; they stay authoritative when a generator made
    /// them (bolt amendment section 4).
    pub spacings_mm: Vec<f64>,
}

/// The resolved placement of one bolt group (A14.3): the frame, every fastener bearing point,
/// the authoritative spacings, the resolved length and the washer switches. The definition's
/// prototype (A14.2) is placed with one rigid transform per fastener: the bearing face at the
/// bearing point and the stack along `z` towards the nut.
#[derive(Debug, Clone, PartialEq)]
pub struct BoltGroupPlaced {
    /// Unit axis along the row, from `point1` towards `point2`.
    pub x: [f64; 3],
    /// Unit plane axis at zero rotation (`y = z × x`), slid by `on_plane`.
    pub y: [f64; 3],
    /// Unit shank axis at zero rotation, turned by the rotation about `x`.
    pub z: [f64; 3],
    /// Bearing point of every fastener, in group order.
    pub bearings_mm: Vec<[f64; 3]>,
    /// The expanded spacings the group stores; they stay authoritative when a generator made
    /// them (bolt amendment section 4).
    pub spacings_mm: Vec<f64>,
    /// The resolved shank length in millimetres, one for the whole group.
    pub length_mm: f64,
    /// The resolved washer switch under the head.
    pub washer_under_head: bool,
    /// The resolved washer switch under the nut.
    pub washer_under_nut: bool,
    /// The far seat of every fastener's clamped pack, in bearing order: the distance from
    /// the bearing plane to the last material face the fastener crosses (the face its nut
    /// seats on), from the same face-exact intervals the grip reads. A bearing whose
    /// fastener grips nothing carries 0. A stored re-derivation carries none: the seat is
    /// the creation-time geometry decision, not a stored value.
    pub seats_mm: Vec<f64>,
}

/// Expands the spacing pattern to the authoritative list (bolt amendment section 4): the list
/// as authored, `count` equal pitches, or `count` equal pitches ending `offset_end` before the
/// row's end. An `offset_end` pattern that does not fit between the points at the given offsets
/// is refused like an explicit spacing out of range.
fn expand_spacings(
    spacing: &BoltSpacing,
    chord_mm: f64,
    offset_start_mm: f64,
) -> Result<Vec<f64>, CommandError> {
    match spacing {
        BoltSpacing::Spacings(spacings) => Ok(spacings.clone()),
        BoltSpacing::Pitch { count, pitch_mm } => Ok(vec![*pitch_mm; count.saturating_sub(1)]),
        BoltSpacing::OffsetEnd {
            count,
            offset_end_mm,
        } => {
            let pitch = (chord_mm - offset_start_mm - offset_end_mm) / (*count as f64 - 1.0);
            if !pitch.is_finite() || pitch <= 0.0 || pitch > DIMENSION_CAP_MM {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "offset_end_mm",
                    "the row does not fit between the points at the given offsets",
                ));
            }
            Ok(vec![pitch; count.saturating_sub(1)])
        }
    }
}

/// The committed placement values of an A14.3 group (bolt amendment section 4) that the view
/// snapshot re-derives its fasteners from (issue 512). The layer's structural read has already
/// validated them against the pinned definition; this re-derivation refuses any row it cannot
/// place rather than drawing a guess.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredPlacement {
    /// World start of the row in millimetres.
    pub point1_mm: [f64; 3],
    /// World end of the row.
    pub point2_mm: [f64; 3],
    /// Unit normal of the reference plane at zero rotation.
    pub plane_normal_mm: [f64; 3],
    /// Rotation about the row in radians.
    pub rotation_rad: f64,
    /// Offset of the whole group along the plane axis in millimetres.
    pub on_plane_mm: f64,
    /// Offset of the whole group along the shank axis in millimetres.
    pub depth_mm: f64,
    /// Distance from `point1` to the first fastener in millimetres.
    pub offset_start_mm: f64,
    /// The authoritative distances between neighbouring fasteners.
    pub spacings_mm: Vec<f64>,
    /// The distances between neighbouring rows across the row line; empty is one row.
    pub row_spacings_mm: Vec<f64>,
    /// The resolved shank length in millimetres.
    pub length_mm: f64,
    /// Whether a washer sits under the head.
    pub washer_under_head: bool,
    /// Whether a washer sits under the nut.
    pub washer_under_nut: bool,
}

/// The unit frame `(x, y, z)` a group of these points, plane normal and rotation places along:
/// `x` along the row, `z` the shank axis from the head towards the nut, `y = z × x`. The same
/// decision [`place_bolt_group`] makes; a tool reads it to seat the head on the parts.
pub fn group_frame(
    point1: [f64; 3],
    point2: [f64; 3],
    normal: [f64; 3],
    rotation_rad: f64,
) -> Result<Frame, CommandError> {
    frame_of(point1, point2, normal, rotation_rad)
}

/// Unit frame of the group (bolt amendment section 4): `x` along the row, `z` the plane
/// normal's component perpendicular to `x` turned by the rotation about `x`, and `y = z × x`.
/// A normal parallel to the row gives no plane and is `INVALID_ARGUMENT`.
fn frame_of(
    point1: [f64; 3],
    point2: [f64; 3],
    normal: [f64; 3],
    rotation_rad: f64,
) -> Result<Frame, CommandError> {
    let chord = [
        point2[0] - point1[0],
        point2[1] - point1[1],
        point2[2] - point1[2],
    ];
    let length = (chord.iter().map(|v| v * v).sum::<f64>()).sqrt();
    if !length.is_finite() || length < ABSOLUTE_FLOOR_MM {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "point2_mm",
            "the two points of the row are distinct",
        ));
    }
    let x = [chord[0] / length, chord[1] / length, chord[2] / length];
    let dot = x[0] * normal[0] + x[1] * normal[1] + x[2] * normal[2];
    let flat = [
        normal[0] - dot * x[0],
        normal[1] - dot * x[1],
        normal[2] - dot * x[2],
    ];
    let norm = (flat.iter().map(|v| v * v).sum::<f64>()).sqrt();
    if !norm.is_finite() || norm < PARALLEL_FLOOR {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "plane_normal_mm",
            "the plane normal must not be parallel to the row",
        ));
    }
    let (sin, cos) = rotation_rad.sin_cos();
    let at = [flat[0] / norm, flat[1] / norm, flat[2] / norm];
    let turn = [
        x[1] * at[2] - x[2] * at[1],
        x[2] * at[0] - x[0] * at[2],
        x[0] * at[1] - x[1] * at[0],
    ];
    let z = [
        at[0] * cos + turn[0] * sin,
        at[1] * cos + turn[1] * sin,
        at[2] * cos + turn[2] * sin,
    ];
    let y = [
        z[1] * x[2] - z[2] * x[1],
        z[2] * x[0] - z[0] * x[2],
        z[0] * x[1] - z[1] * x[0],
    ];
    Ok((x, y, z))
}

/// One parametric interval in which the shank axis from `origin` runs inside `bounds`, clipped
/// to the non-negative side: parts behind the bearing face grip nothing. `None` when the axis
/// misses the box or only touches it.
fn axis_interval(origin: &[f64; 3], axis: &[f64; 3], bounds: &Bounds) -> Option<(f64, f64)> {
    let [low_axis, high_axis] = *bounds;
    let mut enter = 0.0_f64;
    let mut exit = f64::INFINITY;
    for ((d, at), (low, high)) in axis
        .iter()
        .zip(origin.iter())
        .zip(low_axis.iter().zip(high_axis.iter()))
    {
        let (at, low, high, d) = (*at, *low, *high, *d);
        if d.abs() < SLAB_PARALLEL {
            if at < low || at > high {
                return None;
            }
        } else {
            let mut near = (low - at) / d;
            let mut far = (high - at) / d;
            if near > far {
                core::mem::swap(&mut near, &mut far);
            }
            enter = enter.max(near);
            exit = exit.min(far);
        }
    }
    let start = enter.max(0.0);
    if !exit.is_finite() || exit <= start {
        return None;
    }
    Some((start, exit))
}

/// The grip of one fastener: the union length of the given axis intervals, overlaps merged.
fn grip_of(mut intervals: Vec<(f64, f64)>) -> f64 {
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut total = 0.0;
    let mut run: Option<(f64, f64)> = None;
    for (start, end) in intervals {
        match run {
            Some((from, far)) if start <= far => run = Some((from, far.max(end))),
            Some((from, far)) => {
                total += far - from;
                run = Some((start, end));
            }
            None => run = Some((start, end)),
        }
    }
    if let Some((from, far)) = run {
        total += far - from;
    }
    total
}

/// The dot product of two 3-vectors.
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The cross product of two 3-vectors.
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The rounding of stored geometry a committed length is compared through, in millimetres.
const LENGTH_ROUNDING_MM: f64 = 1e-3;

/// The number of rays on the bearing ring that measure a part's grip next to the axis itself
/// (issue 555 finding 1): eight, 45 degrees apart, so a ring that touches material on any side
/// of a hole or an outline edge is seen.
pub const BEARING_RAYS: usize = 8;

/// The offsets from a bearing point of the grip rays: the axis itself first, then
/// [`BEARING_RAYS`] points on the bearing ring in the group's `x`/`y` plane. The ring radius
/// lies midway between the clearance hole (nominal plus the resolved clearance) and the outer
/// edge of what bears on the part — the washer when one is resolved under the head, the head
/// itself otherwise, mirroring `near_washer` — and never inside the hole: a face too small to
/// reach past the hole falls back to a fifth of the hole's radius beyond it.
fn bearing_ray_offsets(
    inputs: &BoltGroupInputs,
    washer_under_head: bool,
    x: [f64; 3],
    y: [f64; 3],
) -> Vec<[f64; 3]> {
    let hole = inputs.resolved_hole_diameter_mm();
    // A hole group has nothing bearing on the part: its ring sits just outside the hole.
    let bearing = inputs.fastener.as_ref().map_or(0.0, |fastener| {
        bearing_diameter(&fastener.spec, washer_under_head)
    });
    ring_offsets(hole, bearing, x, y)
}

/// The outer diameter of what bears on the part: the washer when one is resolved under the
/// head, the head itself otherwise.
fn bearing_diameter(spec: &FastenerSpec, washer_under_head: bool) -> f64 {
    match (washer_under_head, &spec.washer) {
        (true, Some(washer)) => washer.outer_diameter_mm,
        _ => spec.head_across_flats_mm,
    }
}

/// The ray offsets of [`bearing_ray_offsets`] from the hole and bearing diameters.
fn ring_offsets(
    hole_diameter_mm: f64,
    bearing_diameter_mm: f64,
    x: [f64; 3],
    y: [f64; 3],
) -> Vec<[f64; 3]> {
    let hole = hole_diameter_mm / 2.0;
    let bearing = bearing_diameter_mm / 2.0;
    let radius = 0.5 * (hole + bearing.max(hole * 1.2));
    let mut offsets = Vec::with_capacity(BEARING_RAYS + 1);
    offsets.push([0.0; 3]);
    for step in 0..BEARING_RAYS {
        let angle = core::f64::consts::TAU * (step as f64) / (BEARING_RAYS as f64);
        let (sin, cos) = angle.sin_cos();
        offsets.push([
            radius * (cos * x[0] + sin * y[0]),
            radius * (cos * x[1] + sin * y[1]),
            radius * (cos * x[2] + sin * y[2]),
        ]);
    }
    offsets
}

/// The material intervals one part contributes to a fastener's grip: of the axis and the
/// bearing-ring rays (all parallel to the shank, all starting in the bearing plane, so their
/// parameters are comparable), the ray that crosses the most material. Empty when no ray finds
/// any: the fastener does not clamp the part.
fn ring_intervals(
    bearing: &[f64; 3],
    axis: &[f64; 3],
    offsets: &[[f64; 3]],
    faces: &Faces,
    member: Option<&MemberHoleInput>,
    cut_depth: Option<f64>,
) -> Vec<(f64, f64)> {
    let mut best: Vec<(f64, f64)> = Vec::new();
    let mut best_grip = 0.0_f64;
    for offset in offsets {
        let origin = [
            bearing[0] + offset[0],
            bearing[1] + offset[1],
            bearing[2] + offset[2],
        ];
        let mut found = face_intervals(&origin, axis, faces);
        // A bolt normal to an I flange seats on its inner face. The opposite
        // flange is across open air. A tube, by contrast, keeps both walls.
        if let Some(limit) = cut_depth {
            found.retain(|(_, end)| *end <= limit + 1e-6);
        } else if member.is_some_and(|m| {
            m.straight && m.i_section && dot(*axis, m.frame[1]).abs() >= 1.0 - 1e-10
        }) {
            found.truncate(1);
        }
        let grip = grip_of(found.clone());
        if grip > best_grip {
            best_grip = grip;
            best = found;
        }
    }
    best
}

/// The material intervals of one part's solid along the shank half-axis from `origin`: every
/// triangle is intersected double-sided (Möller–Trumbore), the forward hits are sorted, hits
/// that land on one boundary within rounding distance are merged (a ray through a shared
/// triangle edge — the ear-clip diagonal of a cap under a centred bolt, for example — hits
/// both triangles a few ulps apart, and pairing them as zero-length intervals would collapse
/// the grip to nothing), and the rest are paired; an odd count — the bearing point sits
/// inside the part — pairs its first crossing with the bearing face itself. The half-axis
/// never grips behind the bearing. A triangle parallel to the axis within the parallel floor
/// is never crossed, and a ray through an opening crosses no material there (the bearing-ring
/// rays of [`place_bolt_group`] see the material around a clearance hole).
fn face_intervals(origin: &[f64; 3], axis: &[f64; 3], faces: &Faces) -> Vec<(f64, f64)> {
    let mut hits = Vec::new();
    for [a, b, c] in faces {
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let plane = cross(*axis, e2);
        let det = dot(e1, plane);
        let edge = (dot(e1, e1) * dot(e2, e2)).sqrt();
        if !det.is_finite() || det.abs() <= PARALLEL_FLOOR * edge {
            continue;
        }
        let s = [origin[0] - a[0], origin[1] - a[1], origin[2] - a[2]];
        let u = dot(s, plane) / det;
        if !(-SLAB_PARALLEL..=1.0 + SLAB_PARALLEL).contains(&u) {
            continue;
        }
        let v = dot(*axis, cross(s, e1)) / det;
        if v < -SLAB_PARALLEL || u + v > 1.0 + SLAB_PARALLEL {
            continue;
        }
        let t = dot(e2, cross(s, e1)) / det;
        if t >= -SLAB_PARALLEL {
            hits.push(if t < 0.0 { 0.0 } else { t });
        }
    }
    hits.sort_by(f64::total_cmp);
    // One boundary, one hit: ulp-level neighbours are the same crossing seen through two
    // triangles. A micron absorbs the rounding at every magnitude the coordinate cap allows,
    // and no real material face stands within a micron of another.
    let mut merged: Vec<f64> = Vec::with_capacity(hits.len());
    for hit in hits {
        let near = merged
            .last()
            .is_some_and(|last| hit - *last <= ABSOLUTE_FLOOR_MM.max(last.abs() * 1e-9));
        if !near {
            merged.push(hit);
        }
    }
    let mut intervals = Vec::new();
    let mut index = 0usize;
    if merged.len() % 2 == 1 {
        if let Some(first) = merged.first() {
            intervals.push((0.0, *first));
        }
        index = 1;
    }
    while index + 1 < merged.len() {
        if let (Some(start), Some(end)) = (merged.get(index), merged.get(index + 1)) {
            intervals.push((*start, *end));
        }
        index += 2;
    }
    intervals
}

/// With an explicit search length the picked plane can be inside the stack.
/// Find the outer bearing face behind it, even when the centre ray passes
/// through a previously drilled hole. Return the forward reach from that face.
fn seat_head(
    bearing: &mut [f64; 3],
    axis: [f64; 3],
    rays: &[[f64; 3]],
    parts: &[ElementId],
    bounds: &BTreeMap<ElementId, Bounds>,
    faces: &BTreeMap<ElementId, Faces>,
    depth: Option<f64>,
) -> Option<f64> {
    let half = depth? * 0.5;
    let reverse = axis.map(|v| -v);
    let mut back = 0.0_f64;
    for part in parts {
        let Some((_, exit)) = bounds
            .get(part)
            .and_then(|b| axis_interval(bearing, &reverse, b))
        else {
            continue;
        };
        if let Some(mesh) = faces.get(part) {
            for ray in rays {
                let origin = [
                    bearing[0] + ray[0],
                    bearing[1] + ray[1],
                    bearing[2] + ray[2],
                ];
                for (_, end) in face_intervals(&origin, &reverse, mesh) {
                    if end <= half + 1e-6 {
                        back = back.max(end);
                    }
                }
            }
        } else if exit <= half + 1e-6 {
            back = back.max(exit);
        }
    }
    for (point, direction) in bearing.iter_mut().zip(reverse) {
        *point += back * direction;
    }
    Some(half + back)
}

/// A seated row may have moved backwards from the picked plane.
fn forward_limit(inputs: &BoltGroupInputs, axis: [f64; 3], bearing: [f64; 3]) -> Option<f64> {
    let delta = [
        inputs.point1_mm[0] - bearing[0],
        inputs.point1_mm[1] - bearing[1],
        inputs.point1_mm[2] - bearing[2],
    ];
    inputs
        .cut_depth_mm
        .map(|d| d * 0.5 + inputs.depth_mm + dot(delta, axis))
}

/// The frame of a group and the bearing point of every fastener: the shared placement
/// arithmetic of [`place_bolt_group`] and of a committed group's stored values
/// ([`BoltGroupPlaced::from_stored`]). The bearings start at `offset_start` along the row from
/// the slid first point and step one spacing at a time.
#[allow(clippy::too_many_arguments)]
fn frame_and_bearings(
    point1_mm: [f64; 3],
    point2_mm: [f64; 3],
    plane_normal_mm: [f64; 3],
    rotation_rad: f64,
    on_plane_mm: f64,
    depth_mm: f64,
    offset_start_mm: f64,
    spacings_mm: &[f64],
    row_spacings_mm: &[f64],
) -> Result<(Frame, Vec<[f64; 3]>), CommandError> {
    let (x, y, z) = frame_of(point1_mm, point2_mm, plane_normal_mm, rotation_rad)?;
    // The rows sit across the line at the running sum of their spacings, centred on it.
    let width: f64 = row_spacings_mm.iter().sum();
    let mut across = Vec::with_capacity(row_spacings_mm.len() + 1);
    let mut offset = -width / 2.0;
    across.push(offset);
    for spacing in row_spacings_mm {
        offset += *spacing;
        across.push(offset);
    }
    let mut bearings = Vec::with_capacity((spacings_mm.len() + 1) * across.len());
    for row in across {
        let side = on_plane_mm + row;
        let first = [
            point1_mm[0] + side * y[0] + depth_mm * z[0],
            point1_mm[1] + side * y[1] + depth_mm * z[1],
            point1_mm[2] + side * y[2] + depth_mm * z[2],
        ];
        let mut along = offset_start_mm;
        for index in 0..=spacings_mm.len() {
            bearings.push([
                first[0] + along * x[0],
                first[1] + along * x[1],
                first[2] + along * x[2],
            ]);
            let Some(next) = spacings_mm.get(index) else {
                break;
            };
            along += *next;
        }
    }
    Ok(((x, y, z), bearings))
}

/// Places the group (bolt amendment section 4): the frame, the authoritative spacings, the
/// bearing points and the one length for the whole group. The crossing admission stays the
/// conservative box decision of A05: every listed part must be crossed by the axis of at
/// least one fastener. The grip is the clamped pack between the bearing faces (issue 555
/// finding 1): a fastener always stands in a hole, and the head and the nut bear on the ring
/// of material around it, not on the axis line. So the grip of a part is measured along the
/// axis *and* along [`BEARING_RAYS`] rays parallel to it on the bearing ring (midway between
/// the clearance hole's radius and the washer's — or, without a washer, the head's — outer
/// radius), each through the actual faces of the part (the axis crossings of its world
/// triangles, paired into material intervals — exact under any placement rotation, issue 519
/// defect B); the part contributes the intervals of its ray with the most material. A coaxial
/// clearance hole therefore grips the slab around it whoever cut it — the group itself, another
/// group, `add-hole` or `create-plate --hole-round` — and the length no longer depends on the
/// order of the operations. A part without an entry in `faces` grips per its conservative box,
/// which errs long and never under. A listed part whose box the axes cross but whose bearing
/// ring no fastener ever finds material in (every crossing falls into a larger opening or past
/// the part's outline) is refused: the group would not clamp it. `auto` picks the smallest
/// standard length that covers the largest grip plus the head height, the washers the shank
/// passes through (under the head and under the nut, when placed), the nut and the thread
/// protrusion, so every fastener of the group is identical. The bearing plane is the joint
/// face: the head assembly stacks outside the joint and the nut stack hangs downward from the
/// thread tip, so the covering length seats the nut washer exactly on the far plate (issue
/// 555 audit item 9, the review on the 1111 batch; EN 1993-1-8 3.6 / EN 15048-1 clamp
/// length). A fixed length shorter than that same requirement is refused.
pub fn place_bolt_group(
    inputs: &BoltGroupInputs,
    bounds: &BTreeMap<ElementId, Bounds>,
    faces: &BTreeMap<ElementId, Faces>,
) -> Result<BoltGroupPlaced, CommandError> {
    place_bolt_group_with_members(inputs, bounds, faces, &BTreeMap::new())
}

/// Like [place_bolt_group], accounting for accessible inner faces of I-section flanges.
pub fn place_bolt_group_with_members(
    inputs: &BoltGroupInputs,
    bounds: &BTreeMap<ElementId, Bounds>,
    faces: &BTreeMap<ElementId, Faces>,
    members: &BTreeMap<ElementId, MemberHoleInput>,
) -> Result<BoltGroupPlaced, CommandError> {
    place(inputs, bounds, faces, members, None)
}

/// Places a group. `kept_length_mm` is the length a group already has when it only follows a
/// moved part: it stays when no length covers the pack, so the move is not refused and the short
/// bolts show as an error (see [`missing_length_mm`]).
fn place(
    inputs: &BoltGroupInputs,
    bounds: &BTreeMap<ElementId, Bounds>,
    faces: &BTreeMap<ElementId, Faces>,
    members: &BTreeMap<ElementId, MemberHoleInput>,
    kept_length_mm: Option<f64>,
) -> Result<BoltGroupPlaced, CommandError> {
    inputs.validate_arguments()?;
    let spec = inputs.fastener.as_ref().map(|fastener| &fastener.spec);
    let washer_under_head =
        spec.is_some_and(|spec| inputs.washer_under_head.unwrap_or(spec.washer_under_head));
    let washer_under_nut =
        spec.is_some_and(|spec| inputs.washer_under_nut.unwrap_or(spec.washer_under_nut));
    if washer_under_head && spec.is_some_and(|spec| spec.washer.is_none()) {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "washer_under_head",
            "the definition carries no washer to place under the head",
        ));
    }
    if washer_under_nut
        && spec.is_some_and(|spec| spec.washer.is_none() || spec.kind == FastenerKind::Screw)
    {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "washer_under_nut",
            "a washer under the nut needs a washer and a nut",
        ));
    }
    let chord = chord_of(inputs.point1_mm, inputs.point2_mm);
    let spacings = expand_spacings(&inputs.spacing, chord, inputs.offset_start_mm)?;
    let ((x, y, z), mut bearings) = frame_and_bearings(
        inputs.point1_mm,
        inputs.point2_mm,
        inputs.plane_normal_mm,
        inputs.rotation_rad,
        inputs.on_plane_mm,
        inputs.depth_mm,
        inputs.offset_start_mm,
        &spacings,
        &inputs.row_spacings_mm,
    )?;
    // The grip decides the one length of the group; the crossing stays the box admission, the
    // length itself follows the faces on the bearing ring.
    let rays = bearing_ray_offsets(inputs, washer_under_head, x, y);
    let mut crossed = vec![false; inputs.parts.len()];
    let mut clamped = vec![false; inputs.parts.len()];
    let mut max_grip = 0.0_f64;
    let mut seats = Vec::with_capacity(bearings.len());
    for bearing in &mut bearings {
        let limit = seat_head(
            bearing,
            z,
            &rays,
            &inputs.parts,
            bounds,
            faces,
            inputs.cut_depth_mm,
        );
        let mut intervals = Vec::new();
        for (index, part) in inputs.parts.iter().enumerate() {
            let Some(admitted) = bounds.get(part).and_then(|b| axis_interval(bearing, &z, b))
            else {
                continue;
            };
            if let Some(done) = crossed.get_mut(index) {
                *done = true;
            }
            let found = match faces.get(part) {
                Some(part_faces) => {
                    ring_intervals(bearing, &z, &rays, part_faces, members.get(part), limit)
                }
                None if limit.is_some_and(|limit| admitted.1 > limit + 1e-6) => Vec::new(),
                None => vec![admitted],
            };
            if !found.is_empty()
                && let Some(done) = clamped.get_mut(index)
            {
                *done = true;
            }
            intervals.extend(found);
        }
        // The far seat of this fastener's pack: the last material face its clamped stack
        // reaches, exactly what the generated member holes bound their extent by (the F06
        // member-hole amendment: the extent covers only the stack the fastener crosses).
        seats.push(
            intervals
                .iter()
                .map(|interval| interval.1)
                .fold(0.0, f64::max),
        );
        // The shank also bridges the air between separated walls, so the pack is measured to its
        // far face and not as the sum of its material.
        max_grip = max_grip.max(seats.last().copied().unwrap_or_default());
    }
    if crossed.iter().any(|done| !done) {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "parts",
            "a listed part is never crossed by the axis of a fastener",
        ));
    }
    if clamped.iter().any(|done| !done) {
        if inputs.cut_depth_mm.is_some() {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "cut_depth_mm",
                "cut depth does not reach a complete wall of every selected part",
            ));
        }
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "parts",
            "a listed part is never clamped: every fastener crossing it falls into an opening \
             or past its outline, so no bearing ring finds its material",
        ));
    }
    // A hole group has no fastener and so no length: the stored length is zero.
    let Some(spec) = spec else {
        return Ok(BoltGroupPlaced {
            x,
            y,
            z,
            bearings_mm: bearings,
            spacings_mm: spacings,
            length_mm: 0.0,
            washer_under_head,
            washer_under_nut,
            seats_mm: seats,
        });
    };
    let required = required_length_mm(spec, washer_under_head, washer_under_nut, max_grip);
    let length = match inputs.length {
        BoltLength::Auto => spec
            .lengths_mm
            .iter()
            .find(|l| **l >= required)
            .copied()
            .or(kept_length_mm)
            .ok_or_else(|| {
                CommandError::new(
                    ErrorCode::UnsupportedGeometry,
                    "length",
                    "no standard length covers the grip, the nut and the protrusion",
                )
            })?,
        BoltLength::Fixed(length) if length >= required || kept_length_mm.is_some() => length,
        BoltLength::Fixed(_) => {
            return Err(CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "length_mm",
                "the fixed length does not cover the grip, the nut and the protrusion",
            ));
        }
    };
    Ok(BoltGroupPlaced {
        x,
        y,
        z,
        bearings_mm: bearings,
        spacings_mm: spacings,
        length_mm: length,
        washer_under_head,
        washer_under_nut,
        seats_mm: seats,
    })
}

/// The distance between the row's two points, in millimetres: the shared chord of the spacing
/// patterns that fit the row between its ends.
fn chord_of(point1_mm: [f64; 3], point2_mm: [f64; 3]) -> f64 {
    (point2_mm[0] - point1_mm[0])
        .hypot((point2_mm[1] - point1_mm[1]).hypot(point2_mm[2] - point1_mm[2]))
}

/// The length a fastener needs to clamp a pack of `grip_mm`, in millimetres. The prototype stacks
/// the head assembly on the outside of the joint, below the bearing plane, and the length runs
/// from the head's far face to the thread tip (issue 562 item 5): the head height is spent before
/// the grip begins, so the length must cover it on top of the grip, the washers, the nut and the
/// protrusion — otherwise the nut lands short of the far plate.
pub fn required_length_mm(
    spec: &FastenerSpec,
    washer_under_head: bool,
    washer_under_nut: bool,
    grip_mm: f64,
) -> f64 {
    let washer = spec.washer.map_or(0.0, |w| w.thickness_mm);
    let washers = [washer_under_head, washer_under_nut]
        .into_iter()
        .filter(|placed| *placed)
        .count() as f64;
    grip_mm
        + washers * washer
        + spec.nut_height_mm.unwrap_or(0.0)
        + spec.head_height_mm
        + spec.thread_protrusion_mm
}

/// The length a committed group needs for the thickest pack its fasteners clamp now, when that is
/// more than the length it has: the parts became thicker or moved apart after the group was
/// placed, and the nut no longer reaches the thread. `None` while the length covers the pack, and
/// when no part could be measured. The pack is measured exactly as [`place_bolt_group`] does, so
/// a group is short here only when the same placement would refuse its length.
#[allow(clippy::too_many_arguments)]
pub fn missing_length_mm(
    placed: &BoltGroupPlaced,
    spec: &FastenerSpec,
    clearance_mm: f64,
    parts: &[ElementId],
    bounds: &BTreeMap<ElementId, Bounds>,
    faces: &BTreeMap<ElementId, Faces>,
    members: &BTreeMap<ElementId, MemberHoleInput>,
    cut_depth: Option<f64>,
) -> Option<f64> {
    let rays = ring_offsets(
        spec.nominal_diameter_mm + clearance_mm,
        bearing_diameter(spec, placed.washer_under_head),
        placed.x,
        placed.y,
    );
    let pack = placed
        .bearings_mm
        .iter()
        .filter_map(|bearing| {
            let mut bearing = *bearing;
            let limit = seat_head(
                &mut bearing,
                placed.z,
                &rays,
                parts,
                bounds,
                faces,
                cut_depth,
            );
            parts
                .iter()
                .filter_map(|part| {
                    let admitted = bounds
                        .get(part)
                        .and_then(|b| axis_interval(&bearing, &placed.z, b))?;
                    match faces.get(part) {
                        Some(part_faces) => ring_intervals(
                            &bearing,
                            &placed.z,
                            &rays,
                            part_faces,
                            members.get(part),
                            limit,
                        )
                        .iter()
                        .map(|(_, end)| *end)
                        .reduce(f64::max),
                        None => limit
                            .is_none_or(|limit| admitted.1 <= limit + 1e-6)
                            .then_some(admitted.1),
                    }
                })
                .reduce(f64::max)
        })
        .reduce(f64::max)?;
    let required = required_length_mm(
        spec,
        placed.washer_under_head,
        placed.washer_under_nut,
        pack,
    );
    (required > placed.length_mm + LENGTH_ROUNDING_MM).then_some(required)
}

/// The far face of the joint each fastener of a committed group clamps, along its shank axis
/// in millimetres from the bearing plane, in bearing order: the furthest material end of the
/// listed parts any of the placement's bearing-ring rays finds (the rays [`place_bolt_group`]
/// measures the grip with). `None` for a fastener whose rays cross none of the parts. The scene seats
/// the nut stack on this face, so a standard length longer than the joint needs protrudes past
/// the nut instead of floating the nut washer off the far plate (issue 562 item 5). The query
/// is pure and bounded like the placement itself.
pub fn far_faces(
    placed: &BoltGroupPlaced,
    spec: &FastenerSpec,
    clearance_mm: f64,
    parts: &[ElementId],
    bounds: &BTreeMap<ElementId, Bounds>,
    faces: &BTreeMap<ElementId, Faces>,
) -> Vec<Option<f64>> {
    far_faces_with_members(
        &mut placed.clone(),
        spec,
        clearance_mm,
        parts,
        bounds,
        faces,
        &BTreeMap::new(),
        None,
    )
}

/// Like [far_faces], accounting for accessible inner faces of I-section flanges.
#[allow(clippy::too_many_arguments)]
pub fn far_faces_with_members(
    placed: &mut BoltGroupPlaced,
    spec: &FastenerSpec,
    clearance_mm: f64,
    parts: &[ElementId],
    bounds: &BTreeMap<ElementId, Bounds>,
    faces: &BTreeMap<ElementId, Faces>,
    members: &BTreeMap<ElementId, MemberHoleInput>,
    cut_depth: Option<f64>,
) -> Vec<Option<f64>> {
    let rays = ring_offsets(
        spec.nominal_diameter_mm + clearance_mm,
        bearing_diameter(spec, placed.washer_under_head),
        placed.x,
        placed.y,
    );
    placed
        .bearings_mm
        .iter_mut()
        .map(|bearing| {
            let cut_depth = seat_head(bearing, placed.z, &rays, parts, bounds, faces, cut_depth);
            parts
                .iter()
                .filter_map(|part| {
                    let admitted = bounds
                        .get(part)
                        .and_then(|b| axis_interval(bearing, &placed.z, b))?;
                    // The furthest material end over every ray, not only the ray with the
                    // most grip: a rib under one side of the ring still carries the washer.
                    let found: Vec<(f64, f64)> = match faces.get(part) {
                        Some(part_faces) => rays
                            .iter()
                            .flat_map(|ray| {
                                ring_intervals(
                                    bearing,
                                    &placed.z,
                                    &[*ray],
                                    part_faces,
                                    members.get(part),
                                    cut_depth,
                                )
                            })
                            .collect(),
                        None => vec![admitted],
                    };
                    found
                        .iter()
                        .map(|(_, end)| *end)
                        .filter(|end| cut_depth.is_none_or(|limit| *end <= limit + 1e-6))
                        .reduce(f64::max)
                })
                .reduce(f64::max)
        })
        .collect()
}

impl BoltGroupPlaced {
    /// The row this placement places: everything but the length the parts' grip decides.
    pub fn row(&self) -> BoltRow {
        BoltRow {
            x: self.x,
            y: self.y,
            z: self.z,
            bearings_mm: self.bearings_mm.clone(),
            spacings_mm: self.spacings_mm.clone(),
        }
    }

    /// The placement a committed group's stored values re-derive: the same frame and bearing
    /// points [`place_bolt_group`] decided at creation, without the part reachability and
    /// length decision the creation ran (the committed record is authoritative). A row whose
    /// stored values give no frame — a degenerate row or a normal parallel to it — is refused,
    /// never guessed.
    pub fn from_stored(stored: &StoredPlacement) -> Result<Self, CommandError> {
        let ((x, y, z), bearings) = frame_and_bearings(
            stored.point1_mm,
            stored.point2_mm,
            stored.plane_normal_mm,
            stored.rotation_rad,
            stored.on_plane_mm,
            stored.depth_mm,
            stored.offset_start_mm,
            &stored.spacings_mm,
            &stored.row_spacings_mm,
        )?;
        Ok(Self {
            x,
            y,
            z,
            bearings_mm: bearings,
            spacings_mm: stored.spacings_mm.clone(),
            length_mm: stored.length_mm,
            washer_under_head: stored.washer_under_head,
            washer_under_nut: stored.washer_under_nut,
            // The seat is the creation-time geometry decision, not a stored value; a
            // re-derivation carries none and consumers that need it re-measure.
            seats_mm: Vec::new(),
        })
    }
}

/// The preview row of the inputs (bolt amendment section 4): the frame, the bearing points and
/// the expanded spacings [`place_bolt_group`] would decide, without the parts' reachability and
/// length decision their geometry decides. A tool preview draws exactly these bearings and the
/// holes [`generate_holes`] cuts at them; whether the parts admit the row stays the commit's
/// decision, so what the preview draws is still the command's ask (the member ghost's rule).
/// The decision is pure, bounded and deterministic, like every engine query.
pub fn preview_row(inputs: &BoltGroupInputs) -> Result<BoltRow, CommandError> {
    inputs.validate_arguments()?;
    let spacings = expand_spacings(
        &inputs.spacing,
        chord_of(inputs.point1_mm, inputs.point2_mm),
        inputs.offset_start_mm,
    )?;
    let ((x, y, z), bearings) = frame_and_bearings(
        inputs.point1_mm,
        inputs.point2_mm,
        inputs.plane_normal_mm,
        inputs.rotation_rad,
        inputs.on_plane_mm,
        inputs.depth_mm,
        inputs.offset_start_mm,
        &spacings,
        &inputs.row_spacings_mm,
    )?;
    Ok(BoltRow {
        x,
        y,
        z,
        bearings_mm: bearings,
        spacings_mm: spacings,
    })
}

/// One generated hole decision (bolt amendment section 5): the plate that owns the record and
/// its authoritative clockwise polygon in the plate's local XY. The record itself is an
/// ordinary A04 hole record; the adapter appends it with a fresh ordinal and replays the
/// plate, so a hole that does not fit refuses the whole command.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedHole {
    /// The plate that will own the record.
    pub part: ElementId,
    /// The round hole polygon in the plate's local XY.
    pub polygon_mm: Vec<[f64; 2]>,
}

/// A world vector in the element-local frame of `placement`: the conjugate (inverse) rotation,
/// normalized first like every placement rotation, so any admitted quaternion is exact.
pub fn to_local_vector(placement: &Placement, world: [f64; 3]) -> [f64; 3] {
    let [x, y, z, w] = placement.orientation_xyzw;
    beamcraft_engine::solid::rotate_vector(world, [-x, -y, -z, w])
}

/// A world point in the element-local frame of `placement`: the translation removed, then the
/// inverse rotation of [`to_local_vector`].
pub fn to_local_point(placement: &Placement, world: [f64; 3]) -> [f64; 3] {
    let t = placement.translation_mm;
    to_local_vector(
        placement,
        [world[0] - t[0], world[1] - t[1], world[2] - t[2]],
    )
}

/// The smallest admitted cosine between the shank axis and a plate's normal for a generated
/// hole: the record is a through hole cut along the plate normal, so an axis more than 60
/// degrees off it would leave the shank outside its own hole for most of the plate.
pub const MIN_HOLE_AXIS_COSINE: f64 = 0.5;

/// Decides the generated holes of a placed group (bolt amendment section 5): with
/// `hole_mode = generate`, one round through hole per crossing fastener on every connected
/// plate, of diameter `nominal + clearance` (the group's own clearance, or the definition's),
/// centred where the shank axis crosses the plate's mid-plane and cut along the plate normal,
/// like any A04 record. The decision runs in the plate's own frame (issue 555 finding 2): the
/// bearing point and the shank direction are carried into element-local coordinates by the
/// inverse of the plate's placement (any rotation), the crossing is decided against the
/// plate-local box `slabs` gives (the contour's extents and the material band of its
/// `thickness_side`, [`crate::engine::command::AuthoredPlate::local_box_mm`]), and the centre
/// is the local point of the axis on the band's mid-plane. A shank axis more than 60 degrees
/// off the plate normal ([`MIN_HOLE_AXIS_COSINE`]) is refused with `UNSUPPORTED_GEOMETRY`.
/// A part named in `members` is skipped here: those are the member parts another decision
/// handles — a caller that decides members itself passes them and takes them through
/// [`generate_member_holes`], and a caller without that decision passes them too and draws
/// no member holes. `hole_mode = none` writes no part. The decision is pure: the same
/// inputs give the same holes.
pub fn generate_holes(
    inputs: &BoltGroupInputs,
    row: &BoltRow,
    slabs: &BTreeMap<ElementId, Bounds>,
    placements: &BTreeMap<ElementId, Placement>,
    members: &BTreeSet<ElementId>,
) -> Result<Vec<GeneratedHole>, CommandError> {
    if inputs.resolved_hole_mode() == HoleMode::None {
        return Ok(Vec::new());
    }
    let mut holes = Vec::new();
    for part in &inputs.parts {
        if members.contains(part) {
            continue;
        }
        let slab = slabs.get(part).ok_or_else(|| {
            CommandError::new(
                ErrorCode::InvalidArgument,
                "parts",
                "a listed part is unreachable",
            )
        })?;
        let placement = placements.get(part).ok_or_else(|| {
            CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "hole_mode",
                "the part has no placement this slice can read",
            )
        })?;
        // The shank direction in the plate's frame: the inverse rotation alone (no translation).
        let axis = to_local_vector(placement, row.z);
        let mid_z = (slab[0][2] + slab[1][2]) / 2.0;
        for bearing in &row.bearings_mm {
            let local = to_local_point(placement, *bearing);
            if axis_interval(&local, &axis, slab).is_none_or(|(_, end)| {
                forward_limit(inputs, row.z, *bearing).is_some_and(|limit| end > limit + 1e-6)
            }) {
                continue;
            }
            if axis[2].abs() < MIN_HOLE_AXIS_COSINE {
                return Err(CommandError::new(
                    ErrorCode::UnsupportedGeometry,
                    "hole_mode",
                    "the shank axis is more than 60 degrees off the plate normal",
                ));
            }
            // The plate-local XY centre: where the shank axis crosses the band's mid-plane.
            let along = (mid_z - local[2]) / axis[2];
            let centre = [local[0] + axis[0] * along, local[1] + axis[1] * along];
            holes.push(GeneratedHole {
                part: *part,
                polygon_mm: plate_hole_polygon(inputs, row, placement, centre)?,
            });
        }
    }
    Ok(holes)
}

/// The authoritative polygon of one generated hole in a plate's local XY, centred at
/// `centre_mm`: the round hole of the group's hole diameter, or its slot, elongated along the
/// in-plane part of the group axis it names (bolt amendment section 5). The window's preview
/// draws the same polygon the command cuts.
pub fn plate_hole_polygon(
    inputs: &BoltGroupInputs,
    row: &BoltRow,
    placement: &Placement,
    centre_mm: [f64; 2],
) -> Result<Vec<[f64; 2]>, CommandError> {
    let diameter = inputs.resolved_hole_diameter_mm();
    match slot_of(inputs, row) {
        Some((direction, length)) => {
            let local = to_local_vector(placement, direction);
            slotted_hole_polygon(
                centre_mm,
                in_plane(
                    local[0],
                    local[1],
                    "the slot axis is more than 60 degrees off the plate's plane",
                )?,
                diameter,
                length,
            )
        }
        None => crate::model::command::HoleSpec::Round {
            centre_mm,
            diameter_mm: diameter,
        }
        .polygon(),
    }
}

/// The slot of a group as a world direction and its overall length, or `None` for round holes.
fn slot_of(inputs: &BoltGroupInputs, row: &BoltRow) -> Option<([f64; 3], f64)> {
    use crate::model::fastener::{HoleType, SlotAxis};
    match inputs.hole_type {
        HoleType::Round => None,
        HoleType::Slotted { length_mm, axis } => Some((
            match axis {
                SlotAxis::X => row.x,
                SlotAxis::Y => row.y,
            },
            length_mm,
        )),
    }
}

/// The unit in-plane direction of a slot from the two in-plane components of its axis. A slot
/// axis more than 60 degrees off the cut plane ([`MIN_HOLE_AXIS_COSINE`]) is refused: its
/// projection would shorten the slot beyond recognition.
fn in_plane(u: f64, v: f64, what: &'static str) -> Result<[f64; 2], CommandError> {
    let norm = u.hypot(v);
    if !(norm.is_finite() && norm >= MIN_HOLE_AXIS_COSINE) {
        return Err(CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "hole_type",
            what,
        ));
    }
    Ok([u / norm, v / norm])
}

/// The member-side facts the generated-hole decision reads for one member part (this slice):
/// its world faces (the same face-exact geometry the grip reads, issue 519 defect B), its
/// member frame — the unit axes `X_r`, `Y_r`, `Z_m` in world coordinates and the world
/// position of the frame origin (the member's first axis point) — and the frame the replay
/// serves (the same axes in element coordinates, which must be the signed coordinate axes,
/// plus the straight-member requirement).
#[derive(Debug, Clone)]
pub struct MemberHoleInput {
    /// An open I section has independently accessible flanges.
    pub i_section: bool,
    /// World-space triangles of the member's stored scene mesh.
    pub faces: Faces,
    /// The member frame axes `X_r`, `Y_r`, `Z_m` in world coordinates.
    pub frame: [[f64; 3]; 3],
    /// The world position of the frame origin (the member's first axis point).
    pub origin_mm: [f64; 3],
    /// The same axes in element coordinates (the replay's servability frame).
    pub element_frame: [[f64; 3]; 3],
    /// Whether the member is a straight single-chord member (a curved member or polybeam
    /// has no straight body for the replay).
    pub straight: bool,
}

/// One generated hole decision on a member part (the F06 member-hole amendment section 3):
/// the member-frame parameters of one transverse round record whose extent covers only the
/// stack the fastener crosses, so a bolt through one flange does not cut the opposite
/// flange. The adapter appends it as an ordinary member-hole record owned by the group and
/// replays the member, so a hole that does not fit refuses the whole command.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedMemberHole {
    /// The member that will own the record.
    pub part: ElementId,
    /// A point on the hole axis in the member frame: where the shank axis crosses the
    /// crossed stack's mid.
    pub axis_point_mm: [f64; 3],
    /// The direction of the hole axis in the member frame: the shank's section-plane
    /// projection, normalized, with no axial component.
    pub axis_direction: [f64; 3],
    /// How far the cutter reaches: a range that spans the crossed stack past both faces.
    pub extent: crate::model::command::HoleExtent,
    /// The authoritative clockwise polygon in the hole frame (x along the member axis, y along
    /// `axis_direction × x`): the round member-hole generator's, or a slot's.
    pub polygon_mm: Vec<[f64; 2]>,
}

/// Decides the generated holes of a placed group on its connected members (the F06
/// member-hole amendment section 3, the member side of the bolt amendment section 5): with
/// `hole_mode = generate`, one round record per fastener whose shank crosses the member's
/// material at the axis, of diameter `nominal + clearance`, cut along the shank's
/// section-plane projection. The record's extent is a range that covers only the stack the
/// fastener crosses — the axis-ray material intervals of the member within the fastener's
/// far seat [`place_bolt_group`] measured — so a bolt through one flange does not cut the
/// opposite flange and a hollow section's two walls cut in one record (the amendment's
/// acceptance cases 2 and 3).
///
/// The decision runs in the member's own frame (the records follow the member when it
/// moves): the bearing and the shank direction are carried into member-frame coordinates
/// through the frame the adapter supplies. A shank axis more than 60 degrees off its
/// section-plane projection ([`MIN_HOLE_AXIS_COSINE`], the plate ceiling mirrored) is
/// refused; within the ceiling the record is a transverse hole centred on the axis — the
/// known A04 ceiling, shared with every hand-placed hole. A curved member or polybeam and
/// a member whose element frame is not the coordinate axes (a roll, a skew) refuse with
/// `UNSUPPORTED_GEOMETRY`, exactly the cases the replay refuses a stored record with.
/// `hole_mode = none` writes no part. The decision is pure: the same inputs give the same
/// holes.
pub fn generate_member_holes(
    inputs: &BoltGroupInputs,
    row: &BoltRow,
    seats: &[f64],
    members: &BTreeMap<ElementId, MemberHoleInput>,
) -> Result<Vec<GeneratedMemberHole>, CommandError> {
    if inputs.resolved_hole_mode() == HoleMode::None {
        return Ok(Vec::new());
    }
    if seats.len() != row.bearings_mm.len() {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "seats",
            "the far seat of every fastener is needed to bound the stack",
        ));
    }
    let diameter = inputs.resolved_hole_diameter_mm();
    let slot = slot_of(inputs, row);
    let mut holes = Vec::new();
    for part in &inputs.parts {
        let Some(member) = members.get(part) else {
            continue;
        };
        if !member.straight {
            return Err(CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "hole_mode",
                "a member hole needs a straight member; curved members and polybeams are \
                 not served",
            ));
        }
        if !crate::engine::member_hole::is_coordinate_frame(&member.element_frame) {
            return Err(CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "hole_mode",
                "a member hole needs a member frame whose axes are the coordinate axes, \
                 without roll",
            ));
        }
        // The shank direction in the member frame, and its section-plane projection: the
        // record's own axis direction (the replay refuses an axial component, so the
        // projection is the record — the plate decision's normal-direction ceiling).
        let axis = [
            dot(row.z, member.frame[0]),
            dot(row.z, member.frame[1]),
            dot(row.z, member.frame[2]),
        ];
        let transverse = (axis[0] * axis[0] + axis[1] * axis[1]).sqrt();
        if !(transverse.is_finite() && transverse >= MIN_HOLE_AXIS_COSINE) {
            return Err(CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "hole_mode",
                "the shank axis is more than 60 degrees off the member's section plane",
            ));
        }
        let (du, dv) = (axis[0] / transverse, axis[1] / transverse);
        // A world point in the member frame: the origin removed, then the frame's axes.
        let local = |world: [f64; 3]| {
            let d = [
                world[0] - member.origin_mm[0],
                world[1] - member.origin_mm[1],
                world[2] - member.origin_mm[2],
            ];
            [
                dot(d, member.frame[0]),
                dot(d, member.frame[1]),
                dot(d, member.frame[2]),
            ]
        };
        for (bearing, seat) in row.bearings_mm.iter().zip(seats) {
            if !seat.is_finite() || *seat <= 0.0 {
                continue;
            }
            // The material the shank crosses at this fastener's axis, bounded by the far
            // seat: the fastener's nut seats there, so material past it is not crossed.
            let stack: Vec<(f64, f64)> = face_intervals(bearing, &row.z, &member.faces)
                .into_iter()
                .filter(|(start, end)| {
                    *start < *seat
                        && forward_limit(inputs, row.z, *bearing)
                            .is_none_or(|limit| *end <= limit + 1e-6)
                })
                .map(|(start, end)| (start, end.min(*seat)))
                .collect();
            let (Some(first), Some(last)) = (stack.first(), stack.last()) else {
                continue;
            };
            // The record's axis point sits at the stack's mid; the range runs from there
            // along the projected direction past both stack faces. The axial tilt of the
            // shank drops out of the extent exactly: the projection is orthogonal to the
            // record direction, so the endpoints' frame coordinates decide it.
            let at = |t: f64| {
                [
                    bearing[0] + row.z[0] * t,
                    bearing[1] + row.z[1] * t,
                    bearing[2] + row.z[2] * t,
                ]
            };
            let centre = local(at(0.5 * (first.0 + last.1)));
            let reach = |world: [f64; 3]| {
                let p = local(world);
                (p[0] - centre[0]) * du + (p[1] - centre[1]) * dv
            };
            let extent = crate::model::command::HoleExtent::Range {
                from_mm: reach(at(first.0)) - crate::engine::member_hole::CUTTER_OVERSHOOT_MM,
                to_mm: reach(at(last.1)) + crate::engine::member_hole::CUTTER_OVERSHOOT_MM,
            };
            let polygon_mm = match slot {
                // The hole frame's x is the member axis (`Z_m`) and its y is `(dv, -du, 0)`.
                Some((direction, length)) => {
                    let m = [
                        dot(direction, member.frame[0]),
                        dot(direction, member.frame[1]),
                        dot(direction, member.frame[2]),
                    ];
                    slotted_hole_polygon(
                        [0.0, 0.0],
                        in_plane(
                            m[2],
                            m[0] * dv - m[1] * du,
                            "the slot axis is more than 60 degrees off the member wall's plane",
                        )?,
                        diameter,
                        length,
                    )?
                }
                None => {
                    crate::model::command::HoleSpec::Member(crate::model::command::MemberHole {
                        axis_point_mm: centre,
                        axis_direction: [du, dv, 0.0],
                        extent,
                        diameter_mm: diameter,
                    })
                    .polygon()?
                }
            };
            holes.push(GeneratedMemberHole {
                part: *part,
                axis_point_mm: centre,
                axis_direction: [du, dv, 0.0],
                extent,
                polygon_mm,
            });
        }
    }
    Ok(holes)
}

/// Kinds of the listed parts: each exists and is a plate, beam or column (an assembly is
/// unsupported, as for a weld). Their existence decides acceptance; they are only read.
fn check_parts(
    parts: &[ElementId],
    kinds: &crate::engine::weld::Parts,
) -> Result<(), CommandError> {
    for part in parts {
        match kinds.kind(part) {
            None => {
                return Err(CommandError::new(
                    ErrorCode::NotFound,
                    "parts",
                    "a part is not in the head revision",
                ));
            }
            Some(crate::engine::weld::PartKind::Part) => {}
            Some(crate::engine::weld::PartKind::Assembly) => {
                return Err(CommandError::new(
                    ErrorCode::UnsupportedGeometry,
                    "parts",
                    "a bolt group joins plates, beams or columns, not assemblies",
                ));
            }
            Some(crate::engine::weld::PartKind::Other) => {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "parts",
                    "a bolt group joins plates, beams or columns",
                ));
            }
        }
    }
    Ok(())
}

impl crate::engine::weld::Parts {
    /// Decides an A14.3 bolt group creation and returns its placement and footprint. Errors
    /// leave nothing applied. The reachability and the length follow
    /// [`place_bolt_group`]; the parts and the pinned definition are only read.
    pub fn create_bolt_group(
        &self,
        command: &CreateBoltGroup,
        bounds: &BTreeMap<ElementId, Bounds>,
        faces: &BTreeMap<ElementId, Faces>,
    ) -> Result<(BoltGroupPlaced, Footprint), CommandError> {
        self.create_bolt_group_with_members(command, bounds, faces, &BTreeMap::new())
    }

    /// Decide the group using the member sections for the flange seats.
    pub fn create_bolt_group_with_members(
        &self,
        command: &CreateBoltGroup,
        bounds: &BTreeMap<ElementId, Bounds>,
        faces: &BTreeMap<ElementId, Faces>,
        members: &BTreeMap<ElementId, MemberHoleInput>,
    ) -> Result<(BoltGroupPlaced, Footprint), CommandError> {
        command.validate_arguments()?;
        if self.kinds.contains_key(&command.new_id) {
            return Err(CommandError::new(
                ErrorCode::DuplicateId,
                "new_id",
                "the identity is already in use",
            ));
        }
        check_parts(&command.inputs.parts, self)?;
        let placed = place_bolt_group_with_members(&command.inputs, bounds, faces, members)?;
        let footprint = Footprint::for_bolt_group(
            command.new_id,
            &command.inputs.parts,
            command
                .inputs
                .fastener
                .as_ref()
                .map(|fastener| fastener.digest),
        )?;
        Ok((placed, footprint))
    }

    /// Decides an A14.3 bolt group edit and returns the new placement and footprint: one atomic
    /// edit and one undo unit, the complete inputs replacing the stored ones. The target must
    /// exist; whether it is a group this slice reads is the adapter's decoded record.
    pub fn update_bolt_group(
        &self,
        command: &UpdateBoltGroup,
        bounds: &BTreeMap<ElementId, Bounds>,
        faces: &BTreeMap<ElementId, Faces>,
    ) -> Result<(BoltGroupPlaced, Footprint), CommandError> {
        self.update_bolt_group_with_members(command, bounds, faces, &BTreeMap::new())
    }

    /// Decide the group using the member sections for the flange seats.
    pub fn update_bolt_group_with_members(
        &self,
        command: &UpdateBoltGroup,
        bounds: &BTreeMap<ElementId, Bounds>,
        faces: &BTreeMap<ElementId, Faces>,
        members: &BTreeMap<ElementId, MemberHoleInput>,
    ) -> Result<(BoltGroupPlaced, Footprint), CommandError> {
        self.decide_update(command, bounds, faces, members, None)
    }

    /// Places a stored group again after one of its parts moved. Unlike an edit of the group, it
    /// keeps `length_mm`, the length the group has, when no length covers the pack any more: the
    /// part moves and the bolts are reported as too short.
    pub fn refit_bolt_group(
        &self,
        command: &UpdateBoltGroup,
        bounds: &BTreeMap<ElementId, Bounds>,
        faces: &BTreeMap<ElementId, Faces>,
        members: &BTreeMap<ElementId, MemberHoleInput>,
        length_mm: f64,
    ) -> Result<(BoltGroupPlaced, Footprint), CommandError> {
        self.decide_update(command, bounds, faces, members, Some(length_mm))
    }

    fn decide_update(
        &self,
        command: &UpdateBoltGroup,
        bounds: &BTreeMap<ElementId, Bounds>,
        faces: &BTreeMap<ElementId, Faces>,
        members: &BTreeMap<ElementId, MemberHoleInput>,
        kept_length_mm: Option<f64>,
    ) -> Result<(BoltGroupPlaced, Footprint), CommandError> {
        command.validate_arguments()?;
        if !self.kinds.contains_key(&command.target_id) {
            return Err(CommandError::new(
                ErrorCode::NotFound,
                "target_id",
                "the group is not in the head revision",
            ));
        }
        check_parts(&command.inputs.parts, self)?;
        let placed = place(&command.inputs, bounds, faces, members, kept_length_mm)?;
        let footprint = Footprint::for_bolt_group_edit(
            command.target_id,
            &command.inputs.parts,
            command
                .inputs
                .fastener
                .as_ref()
                .map(|fastener| fastener.digest),
            command.name.is_some(),
        )?;
        Ok((placed, footprint))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::weld::PartKind;
    use crate::model::command::BoltSpec;
    use crate::model::command::GroupFastener;

    fn id(n: u32) -> ElementId {
        ElementId::parse(&format!("019a7bf0-0000-7000-8000-0000005{n:05}")).unwrap()
    }

    fn spec() -> BoltSpec {
        BoltSpec {
            diameter_mm: 16.0,
            count: 3,
            pitch_mm: 80.0,
            // On the seam of both bounds: the plate is 0..500 in y, the beam +-60, so y = 0.
            origin_mm: [100.0, 0.0, 5.0],
            direction_mm: [1.0, 0.0, 0.0],
        }
    }

    fn command() -> CreateBolt {
        CreateBolt {
            new_id: id(9),
            name: "B".into(),
            main_id: id(1),
            secondary_id: id(2),
            bolt: spec(),
        }
    }

    fn parts() -> crate::engine::weld::Parts {
        let mut parts = crate::engine::weld::Parts::default();
        parts.insert(id(1), PartKind::Part);
        parts.insert(id(2), PartKind::Part);
        parts.insert(id(3), PartKind::Assembly);
        parts.insert(id(4), PartKind::Other);
        parts
    }

    fn bounds(x: f64) -> BTreeMap<ElementId, Bounds> {
        // A plate 0..1000 in x, 0..500 in y, 0..10 in z; a member whose conservative box is the
        // axis line 0..3000 in x expanded to +-60 in y and z.
        let mut map = BTreeMap::new();
        map.insert(id(1), [[0.0, 0.0, 0.0], [x, 500.0, 10.0]]);
        map.insert(id(2), [[-60.0, -60.0, -60.0], [3060.0, 60.0, 60.0]]);
        map
    }

    /// The twelve triangles of one axis-aligned box, outward or inward — the engine pairs the
    /// crossings either way.
    fn box_faces(min: [f64; 3], max: [f64; 3]) -> Faces {
        let corner = |at: [usize; 3]| {
            [
                if at[0] == 0 { min[0] } else { max[0] },
                if at[1] == 0 { min[1] } else { max[1] },
                if at[2] == 0 { min[2] } else { max[2] },
            ]
        };
        let mut faces = Faces::new();
        let mut quad = |a, b, c, d: [usize; 3]| {
            faces.push([corner(a), corner(b), corner(c)]);
            faces.push([corner(a), corner(c), corner(d)]);
        };
        quad([0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]);
        quad([0, 0, 1], [0, 1, 1], [1, 1, 1], [1, 0, 1]);
        quad([0, 0, 0], [0, 0, 1], [1, 0, 1], [1, 0, 0]);
        quad([0, 1, 0], [1, 1, 0], [1, 1, 1], [0, 1, 1]);
        quad([0, 0, 0], [0, 1, 0], [0, 1, 1], [0, 0, 1]);
        quad([1, 0, 0], [1, 0, 1], [1, 1, 1], [1, 1, 0]);
        faces
    }

    /// The exact box faces of every bounds entry: for the axis-aligned prisms of these tests
    /// the box is the true geometry, so the face grip equals the box grip.
    fn box_faces_of(bounds: &BTreeMap<ElementId, Bounds>) -> BTreeMap<ElementId, Faces> {
        bounds
            .iter()
            .map(|(part, slab)| (*part, box_faces(slab[0], slab[1])))
            .collect()
    }

    /// [`place_bolt_group`] over the exact box faces of the given bounds and no own holes: the
    /// default of the axis-aligned tests here. The knee-brace and hole tests supply their own.
    fn place(
        inputs: &BoltGroupInputs,
        bounds: &BTreeMap<ElementId, Bounds>,
    ) -> Result<BoltGroupPlaced, CommandError> {
        place_bolt_group(inputs, bounds, &box_faces_of(bounds))
    }

    #[test]
    fn a_group_reads_both_parts_and_writes_only_itself() {
        let footprint = parts().create_bolt(&command(), &bounds(1000.0)).unwrap();
        for part in [id(1), id(2)] {
            let lifecycle = beamcraft_engine::footprint::Entry {
                target: beamcraft_engine::footprint::Target::Element(part),
                group: beamcraft_engine::footprint::Group::Lifecycle,
            };
            assert!(footprint.reads().contains(&lifecycle));
        }
        assert_eq!(footprint.writes().len(), 7);
        assert!(
            footprint
                .writes()
                .iter()
                .all(|e| e.target == beamcraft_engine::footprint::Target::Element(id(9)))
        );
    }

    #[test]
    fn missing_wrong_kind_and_taken_identities_are_refused() {
        let parts = parts();
        let code = |c: CreateBolt, b: &BTreeMap<ElementId, Bounds>| {
            parts.create_bolt(&c, b).unwrap_err().code
        };
        let unknown = CreateBolt {
            secondary_id: id(7),
            ..command()
        };
        assert_eq!(code(unknown, &bounds(1000.0)), ErrorCode::NotFound);
        let assembly = CreateBolt {
            secondary_id: id(3),
            ..command()
        };
        assert_eq!(
            code(assembly, &bounds(1000.0)),
            ErrorCode::UnsupportedGeometry
        );
        let other = CreateBolt {
            secondary_id: id(4),
            ..command()
        };
        assert_eq!(code(other, &bounds(1000.0)), ErrorCode::InvalidArgument);
        let taken = CreateBolt {
            new_id: id(4),
            ..command()
        };
        assert_eq!(code(taken, &bounds(1000.0)), ErrorCode::DuplicateId);
    }

    #[test]
    fn every_bolt_position_must_lie_on_both_parts() {
        let parts = parts();
        let code = |c: CreateBolt, b: &BTreeMap<ElementId, Bounds>| {
            parts.create_bolt(&c, b).unwrap_err().code
        };
        // Three bolts at x = 100, 180, 260 fit the 1000 mm plate; a 13th bolt at x = 1060
        // leaves it, so the whole group is refused.
        assert!(parts.create_bolt(&command(), &bounds(1000.0)).is_ok());
        let short = CreateBolt {
            bolt: BoltSpec {
                count: 13,
                pitch_mm: 80.0,
                ..spec()
            },
            ..command()
        };
        assert_eq!(code(short, &bounds(1000.0)), ErrorCode::InvalidArgument);
        let out_of_plane = CreateBolt {
            bolt: BoltSpec {
                origin_mm: [100.0, 0.0, 70.0],
                ..spec()
            },
            ..command()
        };
        assert_eq!(
            code(out_of_plane, &bounds(1000.0)),
            ErrorCode::InvalidArgument
        );
        // The first bolt is checked like any other: an origin outside is refused with count 1.
        let single = CreateBolt {
            bolt: BoltSpec {
                count: 1,
                origin_mm: [2000.0, 250.0, 5.0],
                ..spec()
            },
            ..command()
        };
        assert_eq!(code(single, &bounds(1000.0)), ErrorCode::InvalidArgument);
        // A supported part without bounds is unreachable, never guessed.
        let empty = BTreeMap::new();
        assert_eq!(code(command(), &empty), ErrorCode::InvalidArgument);
    }

    /// A washered M16 bolt definition with tight lengths, so the auto boundary is exact.
    fn group_inputs() -> BoltGroupInputs {
        let fastener = crate::model::fastener::FastenerSpec {
            designation: Some("M16".into()),
            standard: None,
            grade: None,
            display_name: None,
            kind: FastenerKind::Bolt,
            head_kind: crate::model::fastener::HeadKind::Hex,
            nominal_diameter_mm: 16.0,
            head_across_flats_mm: 24.0,
            head_height_mm: 10.0,
            nut_across_flats_mm: Some(24.0),
            nut_height_mm: Some(14.8),
            washer: Some(crate::model::fastener::WasherSpec {
                outer_diameter_mm: 30.0,
                inner_diameter_mm: 17.0,
                thickness_mm: 3.0,
            }),
            hole_clearance_mm: 2.0,
            lengths_mm: vec![30.0, 35.0, 40.0, 45.0, 50.0, 60.0, 80.0],
            thread_protrusion_mm: 5.0,
            washer_under_head: true,
            washer_under_nut: true,
            hole_mode: crate::model::fastener::HoleMode::Generate,
            mass_each_kg: None,
        };
        fastener.validate().unwrap();
        BoltGroupInputs {
            row_spacings_mm: Vec::new(),
            parts: vec![id(1), id(2)],
            fastener: Some(GroupFastener {
                digest: beamcraft_model::digest::ContentDigest::from_bytes([3u8; 32]),
                spec: fastener,
            }),
            cut_depth_mm: None,
            hole_diameter_mm: None,
            hole_type: crate::model::fastener::HoleType::Round,
            point1_mm: [0.0, 0.0, 0.0],
            point2_mm: [400.0, 0.0, 0.0],
            plane_normal_mm: [0.0, 0.0, 1.0],
            rotation_rad: 0.0,
            on_plane_mm: 0.0,
            depth_mm: 0.0,
            offset_start_mm: 50.0,
            spacing: BoltSpacing::Spacings(vec![80.0, 90.0]),
            washer_under_head: None,
            washer_under_nut: None,
            length: BoltLength::Auto,
            hole_mode: None,
            hole_clearance_mm: None,
        }
    }

    /// Two identical overlapping plates, each 0..x along the row, 0..500 across and 0..10
    /// thick: every shank crosses both for 10 mm, so the merged grip is 10, not 20.
    fn group_bounds(x: f64) -> BTreeMap<ElementId, Bounds> {
        let mut map = BTreeMap::new();
        for part in [id(1), id(2)] {
            map.insert(part, [[0.0, 0.0, 0.0], [x, 500.0, 10.0]]);
        }
        map
    }

    #[test]
    fn the_frame_follows_points_normal_and_rotation() {
        // A box that every frame of the test crosses, and one long standard length, so the
        // placement resolves whatever the frame is.
        let wide = |map: &mut BTreeMap<ElementId, Bounds>| {
            for part in [id(1), id(2)] {
                map.insert(part, [[-1000.0; 3], [1000.0; 3]]);
            }
        };
        let mut frame = group_inputs();
        frame.fastener.as_mut().unwrap().spec.lengths_mm = vec![2000.0];
        let mut bounds = BTreeMap::new();
        wide(&mut bounds);
        let placed = place(&frame, &bounds).unwrap();
        assert_eq!(placed.x, [1.0, 0.0, 0.0]);
        assert_eq!(placed.y, [0.0, 1.0, 0.0]);
        assert_eq!(placed.z, [0.0, 0.0, 1.0]);
        // Rotation of a quarter turn turns the plane axis up and the shank axis to -y.
        let turned = place(
            &BoltGroupInputs {
                rotation_rad: core::f64::consts::FRAC_PI_2,
                ..frame.clone()
            },
            &bounds,
        )
        .unwrap();
        // Trig carries a few ulps; the unit frame is compared within a micron.
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
        assert!(near(turned.z, [0.0, -1.0, 0.0]));
        assert!(near(turned.y, [0.0, 0.0, 1.0]));
        // on_plane slides across the plane, depth along the shank; both move every bearing.
        let moved = place(
            &BoltGroupInputs {
                on_plane_mm: 12.0,
                depth_mm: -4.0,
                ..frame
            },
            &bounds,
        )
        .unwrap();
        assert_eq!(moved.bearings_mm[0], [50.0, 12.0, -4.0]);
        // The row runs along x from the offset start, then each spacing.
        assert_eq!(
            placed.bearings_mm,
            vec![[50.0, 0.0, 0.0], [130.0, 0.0, 0.0], [220.0, 0.0, 0.0]]
        );
    }

    #[test]
    fn row_spacings_repeat_the_row_across_the_line_centred_on_it() {
        let grid = place(
            &BoltGroupInputs {
                row_spacings_mm: vec![100.0],
                ..group_inputs()
            },
            &group_bounds(1000.0),
        )
        .unwrap();
        // Two rows 100 apart, centred on the line; each repeats the spacings along x.
        assert_eq!(
            grid.bearings_mm,
            vec![
                [50.0, -50.0, 0.0],
                [130.0, -50.0, 0.0],
                [220.0, -50.0, 0.0],
                [50.0, 50.0, 0.0],
                [130.0, 50.0, 0.0],
                [220.0, 50.0, 0.0],
            ]
        );
        // The preview decides the same bearings.
        let row = preview_row(&BoltGroupInputs {
            row_spacings_mm: vec![100.0],
            ..group_inputs()
        })
        .unwrap();
        assert_eq!(row.bearings_mm, grid.bearings_mm);
        // A grid past 512 fasteners and a non-positive row spacing are refused.
        for rows in [vec![1.0; 200], vec![0.0], vec![-10.0], vec![f64::NAN]] {
            assert!(
                preview_row(&BoltGroupInputs {
                    row_spacings_mm: rows.clone(),
                    ..group_inputs()
                })
                .is_err(),
                "{rows:?}"
            );
        }
    }

    #[test]
    fn generators_expand_and_offset_end_follows_the_points() {
        let pitch = place(
            &BoltGroupInputs {
                spacing: BoltSpacing::Pitch {
                    count: 3,
                    pitch_mm: 80.0,
                },
                ..group_inputs()
            },
            &group_bounds(1000.0),
        )
        .unwrap();
        assert_eq!(pitch.spacings_mm, vec![80.0, 80.0]);
        let offset_end = place(
            &BoltGroupInputs {
                spacing: BoltSpacing::OffsetEnd {
                    count: 3,
                    offset_end_mm: 50.0,
                },
                ..group_inputs()
            },
            &group_bounds(1000.0),
        )
        .unwrap();
        // 400 - 50 (start) - 50 (end) over two gaps: the last fastener lies at 350.
        assert_eq!(offset_end.spacings_mm, vec![150.0, 150.0]);
        assert_eq!(offset_end.bearings_mm[2], [350.0, 0.0, 0.0]);
        let moved = place(
            &BoltGroupInputs {
                point2_mm: [600.0, 0.0, 0.0],
                spacing: BoltSpacing::OffsetEnd {
                    count: 3,
                    offset_end_mm: 50.0,
                },
                ..group_inputs()
            },
            &group_bounds(1000.0),
        )
        .unwrap();
        assert_eq!(moved.spacings_mm, vec![250.0, 250.0]);
        // A row that does not fit is refused like an explicit spacing.
        let tight = place(
            &BoltGroupInputs {
                offset_start_mm: 500.0,
                spacing: BoltSpacing::OffsetEnd {
                    count: 3,
                    offset_end_mm: 50.0,
                },
                ..group_inputs()
            },
            &group_bounds(1000.0),
        );
        assert_eq!(tight.unwrap_err().field, "offset_end_mm");
    }

    #[test]
    fn auto_picks_the_smallest_length_that_covers_grip_washer_nut_and_protrusion() {
        // Grip 10 (the two overlapping plates count once) + under-head washer 3 + under-nut
        // washer 3 + nut 14.8 + head 10 (the head assembly lives outside the joint, and the
        // shank's course through it comes off the length) + protrusion 5 = 45.8: the
        // smallest listed length is 50. A wrongly summed grip of 20 would pick 60 (issue
        // 555 audit item 9: the bolt length runs from inside the head, so the under-head
        // washer lies on the shank and counts).
        let placed = place(&group_inputs(), &group_bounds(1000.0)).unwrap();
        assert_eq!(placed.length_mm, 50.0);
        assert!(placed.washer_under_head && placed.washer_under_nut);
        // Without the far washer the requirement is 42.8, so 45 covers it.
        let bare = place(
            &BoltGroupInputs {
                washer_under_nut: Some(false),
                ..group_inputs()
            },
            &group_bounds(1000.0),
        )
        .unwrap();
        assert_eq!(bare.length_mm, 45.0);
        // Without either washer the requirement is 39.8, so 40 covers it.
        let none = place(
            &BoltGroupInputs {
                washer_under_head: Some(false),
                washer_under_nut: Some(false),
                ..group_inputs()
            },
            &group_bounds(1000.0),
        )
        .unwrap();
        assert_eq!(none.length_mm, 40.0);
    }

    #[test]
    fn crossing_and_length_refusals_change_nothing() {
        // A part off the axis is never crossed.
        let off = place(
            &BoltGroupInputs {
                parts: vec![id(1), id(3)],
                ..group_inputs()
            },
            &group_bounds(1000.0),
        );
        assert_eq!(off.unwrap_err().field, "parts");
        // No listed length covers the joint.
        let mut short = group_inputs();
        short.fastener.as_mut().unwrap().spec.lengths_mm = vec![30.0];
        assert_eq!(
            place(&short, &group_bounds(1000.0)).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
        // A fixed length below the requirement is refused; an adequate one is kept.
        let mut fixed = group_inputs();
        fixed.length = BoltLength::Fixed(45.0);
        assert_eq!(
            place(&fixed, &group_bounds(1000.0)).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
        fixed.length = BoltLength::Fixed(50.0);
        assert_eq!(
            place(&fixed, &group_bounds(1000.0)).unwrap().length_mm,
            50.0
        );
        // Degenerate rows and a normal parallel to the row are refused.
        let same = place(
            &BoltGroupInputs {
                point2_mm: [0.0, 0.0, 0.0],
                ..group_inputs()
            },
            &group_bounds(1000.0),
        );
        assert_eq!(same.unwrap_err().field, "point2_mm");
        let parallel = place(
            &BoltGroupInputs {
                plane_normal_mm: [1.0, 0.0, 0.0],
                ..group_inputs()
            },
            &group_bounds(1000.0),
        );
        assert_eq!(parallel.unwrap_err().field, "plane_normal_mm");
    }

    #[test]
    fn washer_switches_follow_the_definition() {
        // A definition without a washer refuses a switch that needs one.
        let mut bare = group_inputs();
        bare.fastener.as_mut().unwrap().spec.washer = None;
        bare.fastener.as_mut().unwrap().spec.washer_under_head = false;
        bare.fastener.as_mut().unwrap().spec.washer_under_nut = false;
        bare.fastener.as_mut().unwrap().spec.validate().unwrap();
        let mut head = bare.clone();
        head.washer_under_head = Some(true);
        assert_eq!(
            place(&head, &group_bounds(1000.0)).unwrap_err().field,
            "washer_under_head"
        );
        let mut nut = bare.clone();
        nut.washer_under_nut = Some(true);
        assert_eq!(
            place(&nut, &group_bounds(1000.0)).unwrap_err().field,
            "washer_under_nut"
        );
        // A screw has no nut, so no washer under one; absent switches take the defaults.
        let mut screw = bare;
        screw.fastener.as_mut().unwrap().spec.kind = FastenerKind::Screw;
        screw.fastener.as_mut().unwrap().spec.nut_across_flats_mm = None;
        screw.fastener.as_mut().unwrap().spec.nut_height_mm = None;
        screw.fastener.as_mut().unwrap().spec.validate().unwrap();
        let mut asked = screw.clone();
        asked.washer_under_nut = Some(true);
        assert_eq!(
            place(&asked, &group_bounds(1000.0)).unwrap_err().field,
            "washer_under_nut"
        );
        asked.washer_under_nut = None;
        asked.washer_under_head = None;
        let placed = place(&asked, &group_bounds(1000.0)).unwrap();
        assert!(!placed.washer_under_head && !placed.washer_under_nut);
        // A screw without a nut needs no nut height in the required length.
        let mut long = screw;
        long.fastener.as_mut().unwrap().spec.lengths_mm = vec![14.0, 30.0, 45.0];
        long.fastener.as_mut().unwrap().spec.validate().unwrap();
        // Grip 10 + protrusion 5 = 15: the smallest listed length is 30.
        assert_eq!(place(&long, &group_bounds(1000.0)).unwrap().length_mm, 30.0);
    }

    /// The placements of the standard two-plate test: identity placements.
    fn hole_args(inputs: &BoltGroupInputs) -> BTreeMap<ElementId, Placement> {
        let mut placements = BTreeMap::new();
        for part in &inputs.parts {
            placements.insert(*part, Placement::IDENTITY);
        }
        placements
    }

    #[test]
    fn a_hole_group_cuts_its_own_diameter_and_slots_without_a_fastener() {
        use crate::model::fastener::{HoleType, SlotAxis};
        let mut inputs = group_inputs();
        inputs.fastener = None;
        inputs.washer_under_head = None;
        inputs.washer_under_nut = None;
        inputs.hole_clearance_mm = None;
        inputs.hole_diameter_mm = Some(26.0);
        let bounds = group_bounds(1000.0);
        // No fastener: no washers and no length, only the row.
        let placed = place(&inputs, &bounds).unwrap();
        assert_eq!(placed.length_mm, 0.0);
        assert!(!placed.washer_under_head && !placed.washer_under_nut);
        let translations = hole_args(&inputs);
        let round = generate_holes(
            &inputs,
            &placed.row(),
            &bounds,
            &translations,
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(round.len(), 6);
        let extent = |polygon: &[[f64; 2]], axis: usize| {
            let values = polygon.iter().map(|p| p[axis]);
            values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
        };
        for hole in &round {
            assert!((extent(&hole.polygon_mm, 0) - 26.0).abs() < 1e-9);
            assert!((extent(&hole.polygon_mm, 1) - 26.0).abs() < 1e-9);
        }
        // A slot along the row (x) runs along the plate's X; across it (y), along its Y.
        for (axis, long, short) in [(SlotAxis::X, 0, 1), (SlotAxis::Y, 1, 0)] {
            let mut slotted = inputs.clone();
            slotted.hole_type = HoleType::Slotted {
                length_mm: 40.0,
                axis,
            };
            let holes = generate_holes(
                &slotted,
                &placed.row(),
                &bounds,
                &translations,
                &BTreeSet::new(),
            )
            .unwrap();
            assert_eq!(holes.len(), 6);
            for hole in &holes {
                assert!((extent(&hole.polygon_mm, long) - 40.0).abs() < 1e-9);
                assert!((extent(&hole.polygon_mm, short) - 26.0).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn generate_holes_cut_every_crossed_plate_at_every_fastener() {
        let inputs = group_inputs();
        let bounds = group_bounds(1000.0);
        let placed = place(&inputs, &bounds).unwrap();
        let translations = hole_args(&inputs);
        let holes = generate_holes(
            &inputs,
            &placed.row(),
            &bounds,
            &translations,
            &BTreeSet::new(),
        )
        .unwrap();
        // Three fasteners, both plates crossed by every axis: one hole each, 18 mm across,
        // centred on the bearing points' XY in the plate's local frame.
        assert_eq!(holes.len(), 6);
        assert!(holes.iter().all(|h| h.polygon_mm.len() >= 16));
        let centres = [(50.0, 0.0), (130.0, 0.0), (220.0, 0.0)];
        for (part_index, chunk) in holes.chunks(3).enumerate() {
            assert_eq!(chunk[0].part, if part_index == 0 { id(1) } else { id(2) });
            for (index, hole) in chunk.iter().enumerate() {
                let (cx, cy) = centres[index];
                let radius = hole
                    .polygon_mm
                    .iter()
                    .map(|p| (p[0] - cx).hypot(p[1] - cy))
                    .fold(0.0_f64, f64::max);
                assert!((radius - 9.0).abs() <= 1e-9, "nominal 16 + clearance 2");
            }
        }
        // The stored records live in the plates' local frames: a translated plate's holes are
        // translated back (the polygon centroid sits on the mapped axis point). Its local box
        // is the world box moved back by the translation.
        let mut moved = translations.clone();
        moved.insert(
            id(1),
            Placement {
                translation_mm: [10.0, 20.0, 0.0],
                ..Placement::IDENTITY
            },
        );
        let mut moved_slabs = bounds.clone();
        moved_slabs.insert(id(1), [[-10.0, -20.0, 0.0], [990.0, 480.0, 10.0]]);
        let local = generate_holes(
            &inputs,
            &placed.row(),
            &moved_slabs,
            &moved,
            &BTreeSet::new(),
        )
        .unwrap();
        let polygon = &local.first().unwrap().polygon_mm;
        let n = polygon.len() as f64;
        let centroid = [
            polygon.iter().map(|p| p[0]).sum::<f64>() / n,
            polygon.iter().map(|p| p[1]).sum::<f64>() / n,
        ];
        assert!((centroid[0] - 40.0).abs() <= 1e-9 && (centroid[1] + 20.0).abs() <= 1e-9);
        // A group's own clearance widens the hole over the definition's.
        let mut wide = inputs.clone();
        wide.hole_clearance_mm = Some(4.0);
        let widened = generate_holes(
            &wide,
            &placed.row(),
            &bounds,
            &translations,
            &BTreeSet::new(),
        )
        .unwrap();
        let radius = widened[0]
            .polygon_mm
            .iter()
            .map(|p| (p[0] - 50.0).hypot(p[1]))
            .fold(0.0_f64, f64::max);
        assert!((radius - 10.0).abs() <= 1e-9);
        // A screw defaults to none and writes no part; an explicit generate overrides it.
        let mut screw = inputs.clone();
        screw.fastener.as_mut().unwrap().spec.kind = FastenerKind::Screw;
        screw.fastener.as_mut().unwrap().spec.nut_across_flats_mm = None;
        screw.fastener.as_mut().unwrap().spec.nut_height_mm = None;
        screw.fastener.as_mut().unwrap().spec.washer_under_nut = false;
        screw.fastener.as_mut().unwrap().spec.validate().unwrap();
        let quiet = generate_holes(
            &screw,
            &placed.row(),
            &bounds,
            &translations,
            &BTreeSet::new(),
        )
        .unwrap();
        assert!(quiet.is_empty());
        let mut asked = screw.clone();
        asked.hole_mode = Some(HoleMode::Generate);
        let forced = generate_holes(
            &asked,
            &placed.row(),
            &bounds,
            &translations,
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(forced.len(), 6);
    }

    #[test]
    fn a_member_part_or_an_uncrossed_span_refuses_or_skips_holes() {
        let inputs = group_inputs();
        let bounds = group_bounds(1000.0);
        let placed = place(&inputs, &bounds).unwrap();
        let translations = hole_args(&inputs);
        // A member part is skipped by the plate decision: the caller decides it through
        // generate_member_holes, so the plates keep only their own holes.
        let members = BTreeSet::from([id(2)]);
        let skipped =
            generate_holes(&inputs, &placed.row(), &bounds, &translations, &members).unwrap();
        assert_eq!(skipped.len(), 3, "the first plate only");
        assert!(skipped.iter().all(|h| h.part == id(1)));
        // A shank axis lying in the plate's plane (more than 60 degrees off its normal) is
        // refused: a through hole along the normal would not hold the shank.
        let mut flat = translations.clone();
        flat.insert(
            id(1),
            Placement {
                orientation_xyzw: [1.0, 0.0, 0.0, 1.0],
                ..Placement::IDENTITY
            },
        );
        let mut flat_slabs = bounds.clone();
        flat_slabs.insert(
            id(1),
            [[-1000.0, -1000.0, -1000.0], [1000.0, 1000.0, 1000.0]],
        );
        assert_eq!(
            generate_holes(&inputs, &placed.row(), &flat_slabs, &flat, &BTreeSet::new())
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        // A part only partly under the row takes only the holes the axes actually cross.
        let mut short = group_bounds(1000.0);
        short.insert(id(1), [[0.0, 0.0, 0.0], [100.0, 500.0, 10.0]]);
        let partial = generate_holes(
            &inputs,
            &placed.row(),
            &short,
            &translations,
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(
            partial.len(),
            4,
            "three holes on the long plate, one on the short"
        );
    }

    /// A bolt through one flange of a member the fastener never reaches across: the
    /// clamped pack is a gusset plate (z 0..10) and the member's lower flange
    /// (z 10..30), so the far seat sits on the flange's top face, 30 mm from the bearing
    /// plane. The member's opposite flange (z 280..300) stands past the row's stations
    /// (x 700..1000), so it is on no shank path at all, yet the body still spans the full
    /// depth there — a `through` record would cut it, the seat-bound one does not. The
    /// member runs along X, its frame the certified one of an X-axis member (X_r = +Y,
    /// Y_r = +Z, Z_m = +X), origin at the world origin of its axis line.
    fn flanged_member_inputs(member: ElementId) -> BTreeMap<ElementId, MemberHoleInput> {
        let mut faces = box_faces([0.0, -100.0, 10.0], [1000.0, 100.0, 30.0]);
        faces.extend(box_faces([700.0, -100.0, 280.0], [1000.0, 100.0, 300.0]));
        let mut inputs = BTreeMap::new();
        inputs.insert(
            member,
            MemberHoleInput {
                i_section: false,
                faces,
                frame: [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
                origin_mm: [0.0, 0.0, 0.0],
                element_frame: [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
                straight: true,
            },
        );
        inputs
    }

    /// The inputs of a group whose parts are one gusset plate under the member: the row
    /// along X at the plate's bottom face, the shank up.
    fn member_group_inputs(member: ElementId) -> BoltGroupInputs {
        let mut inputs = group_inputs();
        inputs.parts = vec![id(1), member];
        inputs
    }

    #[test]
    fn a_generated_member_hole_covers_only_the_stack_its_fastener_crosses() {
        let member = id(3);
        let inputs = member_group_inputs(member);
        let mut bounds = group_bounds(1000.0);
        bounds.insert(member, [[0.0, -100.0, 10.0], [1000.0, 100.0, 300.0]]);
        let mut faces = box_faces_of(&bounds);
        faces.insert(id(1), box_faces([0.0, -250.0, 0.0], [1000.0, 250.0, 10.0]));
        // The member's faces are its two flanges, not the filled box.
        faces.insert(member, {
            let mut flanges = box_faces([0.0, -100.0, 10.0], [1000.0, 100.0, 30.0]);
            flanges.extend(box_faces([700.0, -100.0, 280.0], [1000.0, 100.0, 300.0]));
            flanges
        });
        let placed = place_bolt_group(&inputs, &bounds, &faces).unwrap();
        // The pack is the gusset plus the lower flange: the far seat sits on the flange's
        // top face, 30 mm from the bearing plane, for every fastener.
        assert_eq!(placed.seats_mm, vec![30.0, 30.0, 30.0]);
        let member_inputs = flanged_member_inputs(member);
        let holes = generate_member_holes(&inputs, &placed.row(), &placed.seats_mm, &member_inputs)
            .unwrap();
        // One record per crossing fastener, each covering only the lower flange: the
        // opposite flange (v runs 280..300 in frame coordinates at its own stations) is on
        // no record — the extent ends 1 mm past the crossed stack.
        assert_eq!(holes.len(), 3);
        for (index, hole) in holes.iter().enumerate() {
            assert_eq!(hole.part, member);
            let radius = hole
                .polygon_mm
                .iter()
                .map(|p| p[0].hypot(p[1]))
                .fold(0.0, f64::max);
            assert!((radius - 9.0).abs() < 1e-9, "an 18 mm round hole");
            assert_eq!(hole.axis_direction, [0.0, 1.0, 0.0], "along +Y_r");
            // The axis point sits on the stack's mid: 30 mm from the bearing plane along
            // the shank, at the fastener's own station. In frame coordinates: u = 0 (the
            // row runs along Z_m), v = 20, w = the station.
            let w = [50.0, 130.0, 220.0][index];
            assert!(
                hole.axis_point_mm[0].abs() <= 1e-9
                    && (hole.axis_point_mm[1] - 20.0).abs() <= 1e-9
                    && (hole.axis_point_mm[2] - w).abs() <= 1e-9,
                "axis point {:?}",
                hole.axis_point_mm
            );
            // The range reaches 1 mm past both stack faces, and never into the opposite
            // flange (v runs 280..300 there, far past +11).
            let crate::model::command::HoleExtent::Range { from_mm, to_mm } = &hole.extent else {
                panic!("a generated member hole is a ranged record");
            };
            assert!((from_mm + 11.0).abs() <= 1e-9, "from {from_mm}");
            assert!((to_mm - 11.0).abs() <= 1e-9, "to {to_mm}");
        }
    }

    #[test]
    fn i_flange_seat_and_holes_stop_before_the_opposite_flange() {
        let member = id(3);
        let inputs = member_group_inputs(member);
        let mut bounds = group_bounds(1000.0);
        bounds.insert(member, [[0., -100., 10.], [1000., 100., 300.]]);
        let mut faces = box_faces_of(&bounds);
        faces.insert(id(1), box_faces([0., -250., 0.], [1000., 250., 10.]));
        let mut walls = box_faces([0., -100., 10.], [1000., 100., 30.]);
        walls.extend(box_faces([0., -100., 280.], [1000., 100., 300.]));
        faces.insert(member, walls.clone());
        let mut members = flanged_member_inputs(member);
        let section = members.get_mut(&member).unwrap();
        section.i_section = true;
        section.faces = walls;
        let placed = place_bolt_group_with_members(&inputs, &bounds, &faces, &members).unwrap();
        assert_eq!(placed.seats_mm, vec![30.; 3]);
        let spec = &inputs.fastener.as_ref().unwrap().spec;
        assert_eq!(
            far_faces_with_members(
                &mut placed.clone(),
                spec,
                2.,
                &inputs.parts,
                &bounds,
                &faces,
                &members,
                None
            ),
            vec![Some(30.); 3]
        );
        let holes =
            generate_member_holes(&inputs, &placed.row(), &placed.seats_mm, &members).unwrap();
        assert_eq!(holes.len(), 3);
        assert!(
            holes
                .iter()
                .all(|hole| (hole.axis_point_mm[1] - 20.).abs() < 1e-9)
        );
    }

    #[test]
    fn centred_cut_seats_the_head_outside_the_plate_on_create_and_reopen() {
        let mut inputs = group_inputs();
        inputs.depth_mm = 16.;
        inputs.cut_depth_mm = Some(100.);
        let mut bounds = group_bounds(1000.);
        bounds.insert(id(1), [[0., -250., 0.], [1000., 250., 16.]]);
        bounds.insert(id(2), [[0., -250., 16.], [1000., 250., 28.]]);
        let faces = box_faces_of(&bounds);
        let placed = place_bolt_group(&inputs, &bounds, &faces).unwrap();
        assert_eq!(placed.seats_mm, vec![28.; 3]);
        assert!(placed.bearings_mm.iter().all(|p| p[2] == 0.));
        let mut reopened = placed.clone();
        reopened.bearings_mm = preview_row(&inputs).unwrap().bearings_mm;
        let far = far_faces_with_members(
            &mut reopened,
            &inputs.fastener.as_ref().unwrap().spec,
            2.,
            &inputs.parts,
            &bounds,
            &faces,
            &BTreeMap::new(),
            inputs.cut_depth_mm,
        );
        assert_eq!(reopened.bearings_mm, placed.bearings_mm);
        assert_eq!(far, vec![Some(28.); 3]);
        inputs.cut_depth_mm = Some(30.);
        assert!(place_bolt_group(&inputs, &bounds, &faces).is_err());
    }

    #[test]
    fn a_generated_member_hole_spans_both_walls_of_a_hollow_stack() {
        // The member's material along the shank within the seat: two walls with a cavity
        // between (z 10..25 and 35..50). One record spans entry to exit; the cavity is
        // free space, so the removed material is both walls (the amendment's case 3).
        let member = id(3);
        let mut inputs = member_group_inputs(member);
        // The shank bridges the cavity: 50 to the far wall and 35.8 of hardware, although the
        // two walls and the plate are only 40 of material.
        if let Some(fastener) = &mut inputs.fastener {
            fastener.spec.lengths_mm.push(90.0);
        }
        let mut bounds = group_bounds(1000.0);
        bounds.insert(member, [[0.0, -100.0, 10.0], [1000.0, 100.0, 50.0]]);
        let mut faces = box_faces_of(&bounds);
        faces.insert(id(1), box_faces([0.0, -250.0, 0.0], [1000.0, 250.0, 10.0]));
        faces.insert(member, {
            let mut walls = box_faces([0.0, -100.0, 10.0], [1000.0, 100.0, 25.0]);
            walls.extend(box_faces([0.0, -100.0, 35.0], [1000.0, 100.0, 50.0]));
            walls
        });
        let placed = place_bolt_group(&inputs, &bounds, &faces).unwrap();
        assert_eq!(placed.seats_mm, vec![50.0, 50.0, 50.0]);
        assert_eq!(placed.length_mm, 90.0);
        let mut member_inputs = flanged_member_inputs(member);
        let input = member_inputs.get_mut(&member).unwrap();
        input.faces = faces.get(&member).unwrap().clone();
        let holes = generate_member_holes(&inputs, &placed.row(), &placed.seats_mm, &member_inputs)
            .unwrap();
        assert_eq!(holes.len(), 3);
        let crate::model::command::HoleExtent::Range { from_mm, to_mm } = &holes[0].extent else {
            panic!("a generated member hole is a ranged record");
        };
        // The mid of 10..50 is 30; both ends reach 1 mm past the walls.
        assert!((from_mm + 21.0).abs() <= 1e-9, "from {from_mm}");
        assert!((to_mm - 21.0).abs() <= 1e-9, "to {to_mm}");
    }

    #[test]
    fn a_member_the_fastener_never_crosses_takes_no_hole_and_the_unserved_refuse() {
        let member = id(3);
        let inputs = member_group_inputs(member);
        let row = BoltRow {
            x: [1.0, 0.0, 0.0],
            y: [0.0, 1.0, 0.0],
            z: [0.0, 0.0, 1.0],
            bearings_mm: vec![[50.0, 0.0, 0.0], [130.0, 0.0, 0.0], [220.0, 0.0, 0.0]],
            spacings_mm: vec![80.0, 90.0],
        };
        // No material on the axis past the seat: the stack is empty and the member takes
        // no record, exactly like a bearing that misses a plate's slab.
        let mut member_inputs = flanged_member_inputs(member);
        let input = member_inputs.get_mut(&member).unwrap();
        input.faces = box_faces([0.0, -100.0, 40.0], [1000.0, 100.0, 300.0]);
        let holes =
            generate_member_holes(&inputs, &row, &[30.0, 30.0, 30.0], &member_inputs).unwrap();
        assert!(holes.is_empty());
        // A seat of zero (the fastener grips nothing at that bearing) writes no record.
        let holes = generate_member_holes(&inputs, &row, &[0.0, 0.0, 0.0], &member_inputs).unwrap();
        assert!(holes.is_empty());
        // A curved member or polybeam refuses: the replay has no straight body for it.
        let input = member_inputs.get_mut(&member).unwrap();
        input.straight = false;
        assert_eq!(
            generate_member_holes(&inputs, &row, &[30.0, 30.0, 30.0], &member_inputs)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        // A roll (a non-coordinate element frame) refuses, the replay's own refusal named
        // at the decision.
        let input = member_inputs.get_mut(&member).unwrap();
        input.straight = true;
        input.element_frame = [[0.0, 1.0, 0.0], [0.0, 0.5, 0.5], [0.0, 0.5, -0.5]];
        assert_eq!(
            generate_member_holes(&inputs, &row, &[30.0, 30.0, 30.0], &member_inputs)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        // A shank more than 60 degrees off the section plane (here: purely axial)
        // refuses before any bearing is read, the plate ceiling mirrored.
        let axial = BoltRow {
            z: [1.0, 0.0, 0.0],
            ..row.clone()
        };
        assert_eq!(
            generate_member_holes(
                &inputs,
                &axial,
                &[30.0, 30.0, 30.0],
                &flanged_member_inputs(member)
            )
            .unwrap_err()
            .code,
            ErrorCode::UnsupportedGeometry
        );
        // Seat distances misaligned with the bearings refuse loudly.
        assert_eq!(
            generate_member_holes(&inputs, &row, &[30.0], &flanged_member_inputs(member))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // hole_mode none writes no part.
        let mut quiet = inputs.clone();
        quiet.hole_mode = Some(HoleMode::None);
        assert!(
            generate_member_holes(
                &quiet,
                &row,
                &[30.0, 30.0, 30.0],
                &flanged_member_inputs(member)
            )
            .unwrap()
            .is_empty()
        );
    }

    /// Every generated hole centre, mapped back to world by the plate's placement, lies on a
    /// shank axis of the row: the record is the axis's own crossing (issue 555 finding 2).
    fn assert_holes_on_axes(
        holes: &[GeneratedHole],
        row: &BoltRow,
        placement: &Placement,
        mid_z: f64,
    ) {
        assert!(!holes.is_empty());
        for hole in holes {
            let n = hole.polygon_mm.len() as f64;
            let cx = hole.polygon_mm.iter().map(|p| p[0]).sum::<f64>() / n;
            let cy = hole.polygon_mm.iter().map(|p| p[1]).sum::<f64>() / n;
            let turned =
                beamcraft_engine::solid::rotate_vector([cx, cy, mid_z], placement.orientation_xyzw);
            let world = [
                turned[0] + placement.translation_mm[0],
                turned[1] + placement.translation_mm[1],
                turned[2] + placement.translation_mm[2],
            ];
            let on_axis = row.bearings_mm.iter().any(|b| {
                let d = [world[0] - b[0], world[1] - b[1], world[2] - b[2]];
                let along = dot(d, row.z);
                let off = [
                    d[0] - along * row.z[0],
                    d[1] - along * row.z[1],
                    d[2] - along * row.z[2],
                ];
                dot(off, off).sqrt() <= 1e-6
            });
            assert!(on_axis, "hole centre {world:?} is off every shank axis");
        }
    }

    #[test]
    fn generated_holes_follow_any_plate_rotation() {
        // One plate, 300 x 200 x 10 locally, turned by each placement; the row is laid along
        // the turned plate's local +X at local y = 100 on its top face, with the shank along
        // the turned local -Z. Every crossing fastener cuts one hole whose centre maps back
        // onto its axis, for quarter turns about X and about Y, an arbitrary quaternion and the
        // turn of a `--plane` gusset in the world XZ plane.
        let slab: Bounds = [[0.0, 0.0, 0.0], [300.0, 200.0, 10.0]];
        let cases: [[f64; 4]; 4] = [
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 1.0],
            [0.3, -0.5, 0.2, 0.8],
            // The local frame of `--plane 0,0,0,1,0,0,0,0,1`: x -> +X, y -> +Z, z -> -Y.
            [
                core::f64::consts::FRAC_1_SQRT_2,
                0.0,
                0.0,
                core::f64::consts::FRAC_1_SQRT_2,
            ],
        ];
        for (index, orientation) in cases.into_iter().enumerate() {
            let placement = Placement {
                translation_mm: [17.0, -40.0, 250.0],
                orientation_xyzw: orientation,
            };
            let world = |p: [f64; 3]| {
                let turned = beamcraft_engine::solid::rotate_vector(p, orientation);
                [
                    turned[0] + placement.translation_mm[0],
                    turned[1] + placement.translation_mm[1],
                    turned[2] + placement.translation_mm[2],
                ]
            };
            let normal = beamcraft_engine::solid::rotate_vector([0.0, 0.0, -1.0], orientation);
            let mut inputs = group_inputs();
            // Two coincident plates: a group joins at least two parts.
            inputs.parts = vec![id(1), id(2)];
            inputs.point1_mm = world([0.0, 100.0, 10.0]);
            inputs.point2_mm = world([300.0, 100.0, 10.0]);
            inputs.plane_normal_mm = normal;
            let row = preview_row(&inputs).unwrap();
            let slabs = BTreeMap::from([(id(1), slab), (id(2), slab)]);
            let placements = BTreeMap::from([(id(1), placement), (id(2), placement)]);
            let holes =
                generate_holes(&inputs, &row, &slabs, &placements, &BTreeSet::new()).unwrap();
            assert_eq!(holes.len(), 6, "case {index}");
            assert_holes_on_axes(&holes, &row, &placement, 5.0);
        }
    }

    #[test]
    fn a_bottom_sided_rotated_plate_centres_its_holes_on_its_own_band() {
        // A `bottom` plate's material band is local z in [-10, 0]: the hole centre lies on the
        // axis at local z = -5, so an oblique shank (30 degrees off the normal) still cuts the
        // hole on its own axis (issue 555 finding 3, generate slab).
        let placement = Placement {
            translation_mm: [0.0, 0.0, 0.0],
            orientation_xyzw: [0.0, 1.0, 0.0, 1.0],
        };
        let slab: Bounds = [[0.0, 0.0, -10.0], [300.0, 200.0, 0.0]];
        let world =
            |p: [f64; 3]| beamcraft_engine::solid::rotate_vector(p, placement.orientation_xyzw);
        let (sin, cos) = (30.0_f64).to_radians().sin_cos();
        let mut inputs = group_inputs();
        inputs.parts = vec![id(1), id(2)];
        inputs.point1_mm = world([50.0, 100.0, 0.0]);
        inputs.point2_mm = world([250.0, 100.0, 0.0]);
        inputs.plane_normal_mm = world([sin, 0.0, -cos]);
        let row = preview_row(&inputs).unwrap();
        let slabs = BTreeMap::from([(id(1), slab), (id(2), slab)]);
        let placements = BTreeMap::from([(id(1), placement), (id(2), placement)]);
        let holes = generate_holes(&inputs, &row, &slabs, &placements, &BTreeSet::new()).unwrap();
        assert_holes_on_axes(&holes, &row, &placement, -5.0);
    }

    #[test]
    fn create_and_update_decide_identity_parts_and_read_the_definition() {
        let parts = parts();
        let command = CreateBoltGroup {
            new_id: id(9),
            name: "G".into(),
            inputs: group_inputs(),
        };
        let bounds = group_bounds(1000.0);
        let (placed, footprint) = parts
            .create_bolt_group(&command, &bounds, &box_faces_of(&bounds))
            .unwrap();
        assert_eq!(placed.length_mm, 50.0);
        // The parts' lifecycles and the definition are read; the group is written.
        assert!(
            footprint
                .reads()
                .contains(&beamcraft_engine::footprint::Entry {
                    target: beamcraft_engine::footprint::Target::Definition(
                        beamcraft_model::digest::ContentDigest::from_bytes([3u8; 32])
                    ),
                    group: beamcraft_engine::footprint::Group::Relationship,
                })
        );
        // A taken identity outside the parts list is DuplicateId; one of the parts is the
        // model's own-part refusal.
        let taken = CreateBoltGroup {
            new_id: id(4),
            ..command.clone()
        };
        assert_eq!(
            parts
                .create_bolt_group(&taken, &bounds, &box_faces_of(&bounds))
                .unwrap_err()
                .code,
            ErrorCode::DuplicateId
        );
        let unknown = CreateBoltGroup {
            inputs: BoltGroupInputs {
                parts: vec![id(1), id(7)],
                ..group_inputs()
            },
            ..command.clone()
        };
        assert_eq!(
            parts
                .create_bolt_group(&unknown, &bounds, &box_faces_of(&bounds))
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        let assembly = CreateBoltGroup {
            inputs: BoltGroupInputs {
                parts: vec![id(1), id(3)],
                ..group_inputs()
            },
            ..command.clone()
        };
        assert_eq!(
            parts
                .create_bolt_group(&assembly, &bounds, &box_faces_of(&bounds))
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        let other = CreateBoltGroup {
            inputs: BoltGroupInputs {
                parts: vec![id(1), id(4)],
                ..group_inputs()
            },
            ..command.clone()
        };
        assert_eq!(
            parts
                .create_bolt_group(&other, &bounds, &box_faces_of(&bounds))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // The update decision reads before it places and names its target.
        let edit = UpdateBoltGroup {
            target_id: id(9),
            name: None,
            inputs: group_inputs(),
        };
        assert_eq!(
            parts
                .update_bolt_group(&edit, &bounds, &box_faces_of(&bounds))
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        let mut with_group = crate::engine::weld::Parts::default();
        with_group.insert(id(1), PartKind::Part);
        with_group.insert(id(2), PartKind::Part);
        with_group.insert(id(9), PartKind::Other);
        let (placed, footprint) = with_group
            .update_bolt_group(&edit, &bounds, &box_faces_of(&bounds))
            .unwrap();
        assert_eq!(placed.bearings_mm.len(), 3);
        // The group's shape inputs and record are written; a repin that pins in the same
        // transaction writes the definition's entry as well.
        let element_writes = footprint
            .writes()
            .iter()
            .filter(|e| e.target == beamcraft_engine::footprint::Target::Element(id(9)))
            .count();
        assert_eq!(element_writes, 2);
        assert_eq!(footprint.writes().len(), 3);
    }

    /// The knee brace of issue 519, at the dimensions of the CLI joint: a 12 mm gusset stood
    /// up in the world XZ plane over x in [450, 850], z in [1400, 1800], and a 60 x 60 brace
    /// swept 800 mm along its local +Z, turned 40 degrees about +Y and set down at
    /// (100, 0, 1100). The row runs along +X with the shanks along +Y, bearings inside both
    /// parts at y = -6.5, so the requirement lands strictly inside a length step and no
    /// rounding can move the pick.
    fn knee_inputs() -> BoltGroupInputs {
        let fastener = crate::model::fastener::FastenerSpec {
            designation: Some("M12".into()),
            standard: None,
            grade: None,
            display_name: None,
            kind: FastenerKind::Bolt,
            head_kind: crate::model::fastener::HeadKind::Hex,
            nominal_diameter_mm: 12.0,
            head_across_flats_mm: 18.0,
            head_height_mm: 7.5,
            nut_across_flats_mm: Some(18.0),
            nut_height_mm: Some(9.0),
            washer: Some(crate::model::fastener::WasherSpec {
                outer_diameter_mm: 24.0,
                inner_diameter_mm: 13.0,
                thickness_mm: 2.0,
            }),
            hole_clearance_mm: 1.5,
            // The face grip is 36.5 (36.5 + washer 2 + nut 9 + head 7.5 + protrusion 3 = 58):
            // the listed 55 refuses and the listed 60 covers, which pins the grip between
            // them.
            lengths_mm: vec![30.0, 40.0, 50.0, 55.0, 60.0, 80.0],
            thread_protrusion_mm: 3.0,
            washer_under_head: true,
            washer_under_nut: true,
            hole_mode: crate::model::fastener::HoleMode::None,
            mass_each_kg: None,
        };
        fastener.validate().unwrap();
        BoltGroupInputs {
            row_spacings_mm: Vec::new(),
            parts: vec![id(1), id(2)],
            fastener: Some(GroupFastener {
                digest: beamcraft_model::digest::ContentDigest::from_bytes([4u8; 32]),
                spec: fastener,
            }),
            cut_depth_mm: None,
            hole_diameter_mm: None,
            hole_type: crate::model::fastener::HoleType::Round,
            point1_mm: [500.0, -6.5, 1600.0],
            point2_mm: [650.0, -6.5, 1600.0],
            plane_normal_mm: [0.0, 1.0, 0.0],
            rotation_rad: 0.0,
            on_plane_mm: 0.0,
            depth_mm: 0.0,
            offset_start_mm: 25.0,
            spacing: BoltSpacing::Spacings(vec![100.0]),
            washer_under_head: None,
            washer_under_nut: None,
            length: BoltLength::Auto,
            hole_mode: None,
            hole_clearance_mm: None,
        }
    }

    /// The same joint as the adapter derives it: the plate's exact contour box and the brace's
    /// world axis expanded by half the section's bounding-box diagonal, which a 40-degree
    /// placement inflates far past the solid along the shank.
    fn knee_bounds() -> BTreeMap<ElementId, Bounds> {
        let (sin, cos) = (40.0_f64).to_radians().sin_cos();
        let reach = 0.5 * (60.0f64.hypot(60.0));
        let end = [100.0 + 800.0 * sin, 0.0, 1100.0 + 800.0 * cos];
        let mut map = BTreeMap::new();
        map.insert(
            id(1),
            [
                [
                    (100.0 - reach).min(end[0] - reach),
                    -reach,
                    (1100.0 - reach).min(end[2] - reach),
                ],
                [
                    (100.0 + reach).max(end[0] + reach),
                    reach,
                    (1100.0 + reach).max(end[2] + reach),
                ],
            ],
        );
        map.insert(id(2), [[450.0, -12.0, 1400.0], [850.0, 0.0, 1800.0]]);
        map
    }

    /// The world triangles of the knee-brace joint: the gusset is the exact 12 mm slab, the
    /// brace its square section swept 800 mm along the local +Z turned 40 degrees about +Y.
    /// The faces are double-sided; the engine pairs the crossings either way.
    fn knee_faces() -> BTreeMap<ElementId, Faces> {
        let (sin, cos) = (40.0_f64).to_radians().sin_cos();
        // The brace's corners in its local frame, turned about +Y and set down at
        // (100, 0, 1100): x' = x cos + z sin, z' = -x sin + z cos.
        let at =
            |x: f64, y: f64, z: f64| [x * cos + z * sin + 100.0, y, -x * sin + z * cos + 1100.0];
        let mut faces = Faces::new();
        let mut quad = |a, b, c, d| {
            faces.push([a, b, c]);
            faces.push([a, c, d]);
        };
        let (w, l) = (30.0_f64, 800.0_f64);
        quad(
            at(-w, -w, 0.0),
            at(w, -w, 0.0),
            at(w, w, 0.0),
            at(-w, w, 0.0),
        );
        quad(at(-w, -w, l), at(-w, w, l), at(w, w, l), at(w, -w, l));
        quad(at(-w, -w, 0.0), at(-w, -w, l), at(w, -w, l), at(w, -w, 0.0));
        quad(at(-w, w, 0.0), at(w, w, 0.0), at(w, w, l), at(-w, w, l));
        quad(at(-w, -w, 0.0), at(-w, w, 0.0), at(-w, w, l), at(-w, -w, l));
        quad(at(w, -w, 0.0), at(w, -w, l), at(w, w, l), at(w, w, 0.0));
        let mut map = BTreeMap::new();
        map.insert(id(1), faces);
        map.insert(
            id(2),
            box_faces([450.0, -12.0, 1400.0], [850.0, 0.0, 1800.0]),
        );
        map
    }

    #[test]
    fn the_far_face_is_where_the_joint_ends_on_each_shank() {
        // Issue 562 item 5: the scene seats the nut stack on the joint's far face. For the
        // knee the first fastener's rays leave the brace solid 36.5 mm from the bearing (its
        // face grip); a part list without the brace still finds the plate; an empty list
        // finds nothing.
        let bounds = knee_bounds();
        let faces = knee_faces();
        let inputs = knee_inputs();
        let placed = place_bolt_group(&inputs, &bounds, &faces).unwrap();
        let clearance = inputs.resolved_hole_clearance_mm().unwrap();
        let far = far_faces(
            &placed,
            &inputs.fastener.as_ref().unwrap().spec,
            clearance,
            &inputs.parts,
            &bounds,
            &faces,
        );
        assert_eq!(far.len(), 2);
        let first = far.first().copied().flatten().unwrap();
        assert!((first - 36.5).abs() < 1e-6, "{far:?}");
        // The length (60) covers the face plus the nut stack and the protrusion, so the
        // seated washer sits at or below where the tip-hung one would.
        assert!(first <= placed.length_mm);
        let plate_only = far_faces(
            &placed,
            &inputs.fastener.as_ref().unwrap().spec,
            clearance,
            &[id(2)],
            &bounds,
            &faces,
        );
        assert!(plate_only.iter().all(Option::is_some), "{plate_only:?}");
        let none = far_faces(
            &placed,
            &inputs.fastener.as_ref().unwrap().spec,
            clearance,
            &[],
            &bounds,
            &faces,
        );
        assert!(none.iter().all(Option::is_none));
    }

    #[test]
    fn a_lesser_grip_ray_past_a_gap_still_carries_the_washer() {
        // The furthest material end over every ring ray, not the best-grip ray: a stem grips
        // the axis 100 mm deep while the +X ring ray crosses a 10 mm plate, a 140 mm gap and
        // a flange ending at 160. That ray's grip (20) loses to the stem's (100), so a
        // best-grip pick would seat the nut stack at 100 and float the washer off the flange;
        // the far face is the flange at 160. The flange spans y in [-5, 5] so only the +X ray
        // reaches it, and the 9.375 mm ring radius puts the 45-degree rays in the plate but
        // past the flange.
        let fastener = crate::model::fastener::FastenerSpec {
            designation: Some("M12".into()),
            standard: None,
            grade: None,
            display_name: None,
            kind: FastenerKind::Bolt,
            head_kind: crate::model::fastener::HeadKind::Hex,
            nominal_diameter_mm: 12.0,
            head_across_flats_mm: 18.0,
            head_height_mm: 7.5,
            nut_across_flats_mm: Some(18.0),
            nut_height_mm: Some(9.0),
            washer: Some(crate::model::fastener::WasherSpec {
                outer_diameter_mm: 24.0,
                inner_diameter_mm: 13.0,
                thickness_mm: 2.0,
            }),
            hole_clearance_mm: 1.5,
            lengths_mm: vec![200.0],
            thread_protrusion_mm: 3.0,
            washer_under_head: true,
            washer_under_nut: true,
            hole_mode: crate::model::fastener::HoleMode::None,
            mass_each_kg: None,
        };
        fastener.validate().unwrap();
        let placed = BoltGroupPlaced {
            x: [1.0, 0.0, 0.0],
            y: [0.0, 1.0, 0.0],
            z: [0.0, 0.0, 1.0],
            bearings_mm: vec![[0.0, 0.0, 0.0]],
            spacings_mm: Vec::new(),
            length_mm: 200.0,
            washer_under_head: true,
            washer_under_nut: true,
            seats_mm: Vec::new(),
        };
        // One part: the stem under the whole ring, the plate at the bearing and the flange
        // past the gap on the +X side only.
        let mut part = Faces::new();
        part.extend(box_faces([-5.0, -5.0, 0.0], [5.0, 5.0, 100.0]));
        part.extend(box_faces([6.0, -15.0, 0.0], [14.0, 15.0, 10.0]));
        part.extend(box_faces([6.0, -5.0, 150.0], [14.0, 5.0, 160.0]));
        let mut bounds = BTreeMap::new();
        bounds.insert(id(5), [[-5.0, -15.0, 0.0], [14.0, 15.0, 160.0]]);
        let mut faces = BTreeMap::new();
        faces.insert(id(5), part);
        let far = far_faces(&placed, &fastener, 1.5, &[id(5)], &bounds, &faces);
        assert_eq!(far.len(), 1);
        let first = far.first().copied().flatten().unwrap();
        assert!((first - 160.0).abs() < 1e-6, "{far:?}");
    }

    #[test]
    fn a_rotated_knee_brace_requires_its_face_grip_not_its_box_grip() {
        // The brace's conservative box reaches 48.9 mm along the shank where its solid grips
        // 36.5 mm (from the bearing inside it to the far face), so the requirement is
        // 36.5 + washer 2 + nut 9 + head 7.5 + protrusion 3 = 58 and the smallest covering
        // length is 60, not the box-driven 80 that exceeds every real library length
        // (issue 519 defect B). The second fastener's axis runs past the brace solid at
        // x = 625: the box still admits it, it adds no grip, and the first bearing pins the
        // length.
        let bounds = knee_bounds();
        let faces = knee_faces();
        let placed = place_bolt_group(&knee_inputs(), &bounds, &faces).unwrap();
        assert_eq!(placed.length_mm, 60.0);
        // The grip boundary: a listed 55 refuses, a listed 60 covers the 58 requirement.
        let mut short = knee_inputs();
        short.length = BoltLength::Fixed(55.0);
        assert_eq!(
            place_bolt_group(&short, &bounds, &faces).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
        let mut exact = knee_inputs();
        exact.length = BoltLength::Fixed(60.0);
        assert_eq!(
            place_bolt_group(&exact, &bounds, &faces).unwrap().length_mm,
            60.0
        );
        // A part without faces grips per its conservative box, which errs long: 80, never
        // under the real grip.
        let mut without = faces;
        without.remove(&id(1));
        assert_eq!(
            place_bolt_group(&knee_inputs(), &bounds, &without)
                .unwrap()
                .length_mm,
            80.0
        );
    }

    #[test]
    fn the_grip_merges_the_double_hit_of_a_shared_triangle_edge() {
        // A bolt centred on the plate: the ear-clip diagonal of each cap passes through the
        // axis, so both cap triangles of a face hit a few ulps apart and must merge into one
        // crossing. Pairing them as zero-length intervals would collapse the grip to nothing
        // and resolve a far too short length (issue 519 review).
        let mut inputs = group_inputs();
        inputs.point1_mm = [0.0, 0.0, -5.0];
        inputs.point2_mm = [400.0, 200.0, -5.0];
        inputs.offset_start_mm = 400.0;
        inputs.spacing = BoltSpacing::Spacings(vec![100.0]);
        // The row runs along the caps' (0,0)-(1000,500) ear-clip diagonal, so both bearings
        // land on the shared edge of each cap's two triangles, 5 mm below the plate: the
        // far face is 15 away, so the requirement is 15 + washers 2 x 3 + nut 14.8 + head 10 +
        // protrusion 5 = 50.8 and the length is 60; collapsed (t, t) pairings would pick 40.
        let placed = place(&inputs, &group_bounds(1000.0)).unwrap();
        assert_eq!(placed.length_mm, 60.0);
    }

    #[test]
    fn a_coaxial_hole_grips_its_bearing_ring_whoever_cut_it() {
        // A part whose mesh carries clearance holes coaxial with the shanks — the group's own,
        // another group's, an `add-hole` record — crosses no face on the axis, but the bearing
        // ring around the hole is solid: the grip is the whole pack (issue 555 finding 1;
        // issue 519 review). The second plate carries 20 x 60 rectangular voids around the
        // bearings (50, 250) and (130, 250); its ring rays at +-x find the slab.
        let mut inputs = group_inputs();
        inputs.point1_mm = [0.0, 250.0, 0.0];
        inputs.point2_mm = [400.0, 250.0, 0.0];
        inputs.offset_start_mm = 50.0;
        inputs.spacing = BoltSpacing::Spacings(vec![80.0]);
        let mut bounds = BTreeMap::new();
        bounds.insert(id(1), [[0.0, 0.0, 0.0], [1000.0, 500.0, 10.0]]);
        bounds.insert(id(2), [[0.0, 0.0, 10.0], [1000.0, 500.0, 20.0]]);
        let mut faces = BTreeMap::new();
        faces.insert(id(1), box_faces([0.0, 0.0, 0.0], [1000.0, 500.0, 10.0]));
        faces.insert(
            id(2),
            box_faces([0.0, 0.0, 10.0], [40.0, 500.0, 20.0])
                .into_iter()
                .chain(box_faces([60.0, 0.0, 10.0], [120.0, 500.0, 20.0]))
                .chain(box_faces([140.0, 0.0, 10.0], [1000.0, 500.0, 20.0]))
                .chain(box_faces([40.0, 0.0, 10.0], [60.0, 220.0, 20.0]))
                .chain(box_faces([40.0, 280.0, 10.0], [60.0, 500.0, 20.0]))
                .chain(box_faces([120.0, 0.0, 10.0], [140.0, 220.0, 20.0]))
                .chain(box_faces([120.0, 280.0, 10.0], [140.0, 500.0, 20.0]))
                .collect(),
        );
        // The grip is 20: 20 + head washer 3 + nut washer 3 + nut 14.8 + head 10 + protrusion
        // 5 = 55.8, so the length is 60 — the same as over the solid plates, whatever order
        // the holes and the group were made in.
        let holed = place_bolt_group(&inputs, &bounds, &faces).unwrap();
        let solid = place(&inputs, &bounds).unwrap();
        assert_eq!(holed.length_mm, solid.length_mm);
        assert_eq!(holed.length_mm, 60.0);
    }

    #[test]
    fn a_part_whose_opening_swallows_the_bearing_ring_is_refused() {
        // A listed plate crossed by the axis through an opening wider than the washer: no
        // ray of the bearing ring finds its material, so the group would not clamp it. The
        // part is refused, never silently dropped from the grip (issue 555 finding 1).
        let mut inputs = group_inputs();
        inputs.point1_mm = [0.0, 250.0, 0.0];
        inputs.point2_mm = [400.0, 250.0, 0.0];
        inputs.offset_start_mm = 50.0;
        inputs.spacing = BoltSpacing::Spacings(vec![80.0]);
        let mut bounds = BTreeMap::new();
        bounds.insert(id(1), [[0.0, 0.0, 0.0], [1000.0, 500.0, 10.0]]);
        bounds.insert(id(2), [[0.0, 0.0, 10.0], [1000.0, 500.0, 20.0]]);
        let mut faces = BTreeMap::new();
        faces.insert(id(1), box_faces([0.0, 0.0, 0.0], [1000.0, 500.0, 10.0]));
        // 200 x 200 opening around both bearings.
        faces.insert(
            id(2),
            box_faces([0.0, 0.0, 10.0], [0.0001, 500.0, 20.0])
                .into_iter()
                .chain(box_faces([200.0, 0.0, 10.0], [1000.0, 500.0, 20.0]))
                .chain(box_faces([0.0001, 0.0, 10.0], [200.0, 150.0, 20.0]))
                .chain(box_faces([0.0001, 350.0, 10.0], [200.0, 500.0, 20.0]))
                .collect(),
        );
        let refused = place_bolt_group(&inputs, &bounds, &faces).unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidArgument);
        assert_eq!(refused.field, "parts");
    }

    #[test]
    fn the_bearing_ring_follows_the_washer_actually_placed_under_the_head() {
        // The head-side plate carries, around each bearing, only a square ring of material
        // between half-sizes 10 and 10.8 (z 0..10): the axis falls into the inner void, the
        // rays at the head ring radius 10.5 hit the ring, the rays at the washer radius 12
        // find nothing. With a washer resolved under the head the part honestly refuses;
        // with `washer_under_head: false` the ring must shrink to the head across flats —
        // probing to a washer OD that is not there gave a false "never clamped" (review on
        // issue 555).
        let mut inputs = group_inputs();
        inputs.point1_mm = [0.0, 250.0, 0.0];
        inputs.point2_mm = [400.0, 250.0, 0.0];
        inputs.offset_start_mm = 50.0;
        inputs.spacing = BoltSpacing::Spacings(vec![80.0]);
        inputs.washer_under_head = Some(false);
        let mut bounds = BTreeMap::new();
        bounds.insert(id(1), [[0.0, 0.0, 0.0], [1000.0, 500.0, 10.0]]);
        bounds.insert(id(2), [[0.0, 0.0, 10.0], [1000.0, 500.0, 20.0]]);
        let mut faces = BTreeMap::new();
        let mut rings = Faces::new();
        for bearing_x in [50.0, 130.0] {
            // The square ring between half-sizes 10 and 10.8 around the bearing: four strips.
            let inner = [bearing_x - 10.0, 240.0, 0.0];
            let inner_max = [bearing_x + 10.0, 260.0, 10.0];
            let outer = [bearing_x - 10.8, 239.2, 0.0];
            let outer_max = [bearing_x + 10.8, 260.8, 10.0];
            rings = rings
                .into_iter()
                .chain(box_faces(
                    [outer[0], outer[1], 0.0],
                    [outer_max[0], inner[1], 10.0],
                ))
                .chain(box_faces(
                    [outer[0], inner_max[1], 0.0],
                    [outer_max[0], outer_max[1], 10.0],
                ))
                .chain(box_faces(
                    [outer[0], inner[1], 0.0],
                    [inner[0], inner_max[1], 10.0],
                ))
                .chain(box_faces(
                    [inner_max[0], inner[1], 0.0],
                    [outer_max[0], inner_max[1], 10.0],
                ))
                .collect();
        }
        faces.insert(id(1), rings);
        faces.insert(id(2), box_faces([0.0, 0.0, 10.0], [1000.0, 500.0, 20.0]));
        // Grip 20: 20 + nut washer 3 + nut 14.8 + head 10 + protrusion 5 = 52.8, so the
        // length is 60.
        let placed = place_bolt_group(&inputs, &bounds, &faces).unwrap();
        assert_eq!(placed.length_mm, 60.0);
        // The same geometry with the washer really under the head probes to its OD and
        // refuses: no ray of the ring finds the part.
        let mut washer = inputs;
        washer.washer_under_head = Some(true);
        let refused = place_bolt_group(&washer, &bounds, &faces).unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidArgument);
        assert_eq!(refused.field, "parts");
    }

    #[test]
    fn a_stored_group_re_derives_the_placement_the_creation_decided() {
        let inputs = group_inputs();
        let placed = place(&inputs, &group_bounds(1000.0)).unwrap();
        let stored = crate::engine::bolt::StoredPlacement {
            row_spacings_mm: Vec::new(),
            point1_mm: inputs.point1_mm,
            point2_mm: inputs.point2_mm,
            plane_normal_mm: inputs.plane_normal_mm,
            rotation_rad: inputs.rotation_rad,
            on_plane_mm: inputs.on_plane_mm,
            depth_mm: inputs.depth_mm,
            offset_start_mm: inputs.offset_start_mm,
            spacings_mm: placed.spacings_mm.clone(),
            length_mm: placed.length_mm,
            washer_under_head: placed.washer_under_head,
            washer_under_nut: placed.washer_under_nut,
        };
        // Every stored field re-derives exactly; the seat is the creation-time geometry
        // decision, not a stored value, so a re-derivation carries none.
        let mut re_derived = BoltGroupPlaced::from_stored(&stored).unwrap();
        assert_eq!(re_derived.seats_mm, Vec::new());
        re_derived.seats_mm = placed.seats_mm.clone();
        assert_eq!(re_derived, placed);
        // The arithmetic also agrees for a turned, slid and sunk row with a generator pattern.
        let turned = place(
            &BoltGroupInputs {
                rotation_rad: 1.0,
                on_plane_mm: 7.0,
                depth_mm: -3.0,
                spacing: BoltSpacing::Spacings(vec![40.0, 40.0, 40.0]),
                ..inputs.clone()
            },
            &group_bounds(1000.0),
        )
        .unwrap();
        let stored = crate::engine::bolt::StoredPlacement {
            row_spacings_mm: Vec::new(),
            point1_mm: inputs.point1_mm,
            point2_mm: inputs.point2_mm,
            plane_normal_mm: inputs.plane_normal_mm,
            rotation_rad: 1.0,
            on_plane_mm: 7.0,
            depth_mm: -3.0,
            offset_start_mm: inputs.offset_start_mm,
            spacings_mm: turned.spacings_mm.clone(),
            length_mm: turned.length_mm,
            washer_under_head: turned.washer_under_head,
            washer_under_nut: turned.washer_under_nut,
        };
        let mut re_derived = BoltGroupPlaced::from_stored(&stored).unwrap();
        re_derived.seats_mm = turned.seats_mm.clone();
        assert_eq!(re_derived, turned);
        // A committed row that gives no frame is refused, never guessed: a degenerate row and
        // a normal parallel to the row are the creation's own refusals.
        let degenerate = crate::engine::bolt::StoredPlacement {
            point2_mm: inputs.point1_mm,
            ..stored.clone()
        };
        assert_eq!(
            BoltGroupPlaced::from_stored(&degenerate).unwrap_err().field,
            "point2_mm"
        );
        let parallel = crate::engine::bolt::StoredPlacement {
            plane_normal_mm: [1.0, 0.0, 0.0],
            ..stored
        };
        assert_eq!(
            BoltGroupPlaced::from_stored(&parallel).unwrap_err().field,
            "plane_normal_mm"
        );
    }

    #[test]
    fn the_preview_row_matches_the_placement_the_parts_admit() {
        // The preview decides the same row the commit decides: the frame, the bearings and the
        // spacings agree across the plain and the turned, slid and generated placements; the
        // length and the washers stay the parts' decision.
        let inputs = group_inputs();
        let placed = place(&inputs, &group_bounds(1000.0)).unwrap();
        assert_eq!(preview_row(&inputs).unwrap(), placed.row());
        let turned = BoltGroupInputs {
            rotation_rad: 1.0,
            on_plane_mm: 7.0,
            depth_mm: -3.0,
            spacing: BoltSpacing::Pitch {
                count: 3,
                pitch_mm: 40.0,
            },
            ..inputs.clone()
        };
        let placed = place(&turned, &group_bounds(1000.0)).unwrap();
        assert_eq!(preview_row(&turned).unwrap(), placed.row());
    }

    #[test]
    fn the_preview_row_refuses_what_the_command_refuses() {
        // The argument guard runs first, then the row: the same fields the commit names.
        let inputs = group_inputs();
        assert_eq!(
            preview_row(&BoltGroupInputs {
                spacing: BoltSpacing::Spacings(vec![0.0]),
                ..inputs.clone()
            })
            .unwrap_err()
            .field,
            "spacings_mm"
        );
        assert_eq!(
            preview_row(&BoltGroupInputs {
                point2_mm: inputs.point1_mm,
                ..inputs.clone()
            })
            .unwrap_err()
            .field,
            "point2_mm"
        );
        assert_eq!(
            preview_row(&BoltGroupInputs {
                plane_normal_mm: [1.0, 0.0, 0.0],
                ..inputs.clone()
            })
            .unwrap_err()
            .field,
            "plane_normal_mm"
        );
        // An offset-end row that does not fit between the points is refused like the commit's.
        assert_eq!(
            preview_row(&BoltGroupInputs {
                offset_start_mm: 500.0,
                spacing: BoltSpacing::OffsetEnd {
                    count: 3,
                    offset_end_mm: 50.0,
                },
                ..inputs
            })
            .unwrap_err()
            .field,
            "offset_end_mm"
        );
    }
}
