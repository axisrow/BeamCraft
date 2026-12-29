// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! T03 rigid transforms and arrays: a rotation about a world axis, a mirror about a world
//! plane and the placements of a linear or polar array.
//!
//! A rotation composes with the placement alone: the local shape is untouched. A mirror is not
//! rigid, so it is re-encoded through a linear symmetry `L` of the element's local body:
//! `R' = A·R·L`, `t' = A·t + c`, with `A` the world mirror's linear part and `c` its offset.
//! `L·(local body) = local body'` stays expressible in the authored fields, which makes the
//! world result exact:
//!
//! | Body | `L` | Local fields the mirror rewrites |
//! |------|-----|----------------------------------|
//! | Plate | reflection in the local `z = 0` plane | `thickness_side` flips (top and bottom trade places, middle is its own image); the plane cuts reflect |
//! | Straight member | reflection across the plane perpendicular to the axis | the path reflects (two points), the cuts reflect; the section placement re-encodes for the reversed sweep (the across-width pair stays, the depth position flips with its offset negated, the end offsets stay, the roll becomes `pi - roll`) |
//!
//! Contours, holes and corner treatments are through-thickness or in-plane and need no change.
//! A polybeam or curved member, and a plate with bend records (A10), have no expressible
//! symmetry and refuse a mirror with `UNSUPPORTED_GEOMETRY`. The member re-encode is exact
//! for sections symmetric about their own height axis (I, channel, hollow, lipped C and plain
//! C). An omega (hat) profile is not height-symmetric and its across-width flip is not
//! expressible either, so it refuses rather than silently rebuilding the hat upside-down; the
//! handed profiles (an angle or a Z) and a custom outline keep their documented handedness
//! limit, because the profile sweep keeps the unmirrored profile definition; there is no
//! mirrored-profile definition yet. Arrays reuse the copy rules (fresh identities, freshly
//! minted records) and give each copy the stepped placement.

use crate::engine::command::AuthoredPlate;
use crate::engine::member::AuthoredMember;
use crate::model::command::{ArrayElements, ArrayStep, ElementMirror, ElementRotate};
use crate::model::command::{CutRecord, PlateSide};
use crate::model::edge_cut::EdgeCut;
use beamcraft_model::command::{CommandError, Placement};
use beamcraft_model::error::ErrorCode;

/// A 3x3 matrix, row-major.
type Mat3 = [[f64; 3]; 3];

/// The Hamilton product `a * b`: rotate by `b` first, then by `a`.
fn quat_multiply(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// Scales a quaternion to unit length. The Hamilton product of two unit quaternions can push a
/// component past 1.0 by an ulp (a second quarter turn about Z gives z = `2·sin(45°)·cos(45°)`),
/// and platform libm rounding decides on which side of 1.0 that lands. The drift is rounding,
/// not rotation: renormalizing keeps every composed placement inside the stored `[-1, 1]`
/// component bound (DV-LIM-003) that [`Placement::validate`] checks.
fn quat_normalized(q: [f64; 4]) -> [f64; 4] {
    let [x, y, z, w] = q;
    let norm = ((x * x + y * y) + (z * z + w * w)).sqrt();
    [x / norm, y / norm, z / norm, w / norm]
}

/// The rotation matrix of a unit quaternion (row-major; maps a local vector to world).
fn quat_to_matrix(q: [f64; 4]) -> Mat3 {
    let [x, y, z, w] = q;
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// The unit quaternion of a proper rotation matrix (Shepperd's method); the input must be
/// numerically orthogonal with determinant one, as every matrix this module builds is.
fn quat_from_matrix(m: &Mat3) -> [f64; 4] {
    let trace = m[0][0] + m[1][1] + m[2][2];
    let (x, y, z, w) = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        (
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            0.25 * s,
        )
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        (
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        )
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        (
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        )
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        (
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
            (m[1][0] - m[0][1]) / s,
        )
    };
    let norm = ((x * x + y * y) + (z * z + w * w)).sqrt();
    if norm > 0.0 {
        [x / norm, y / norm, z / norm, w / norm]
    } else {
        // Unreachable for an orthogonal input; the caller validates the result anyway.
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Applies a matrix to a vector.
fn apply(m: &Mat3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Matrix product `a * b`, unrolled over the fixed 3x3 shape.
fn multiply(a: &Mat3, b: &Mat3) -> Mat3 {
    [
        [
            a[0][0] * b[0][0] + a[0][1] * b[1][0] + a[0][2] * b[2][0],
            a[0][0] * b[0][1] + a[0][1] * b[1][1] + a[0][2] * b[2][1],
            a[0][0] * b[0][2] + a[0][1] * b[1][2] + a[0][2] * b[2][2],
        ],
        [
            a[1][0] * b[0][0] + a[1][1] * b[1][0] + a[1][2] * b[2][0],
            a[1][0] * b[0][1] + a[1][1] * b[1][1] + a[1][2] * b[2][1],
            a[1][0] * b[0][2] + a[1][1] * b[1][2] + a[1][2] * b[2][2],
        ],
        [
            a[2][0] * b[0][0] + a[2][1] * b[1][0] + a[2][2] * b[2][0],
            a[2][0] * b[0][1] + a[2][1] * b[1][1] + a[2][2] * b[2][1],
            a[2][0] * b[0][2] + a[2][1] * b[1][2] + a[2][2] * b[2][2],
        ],
    ]
}

/// Unit quaternion of a rotation by `angle_rad` about the unit `axis`.
fn quat_from_axis_angle(axis: [f64; 3], angle_rad: f64) -> [f64; 4] {
    let half = angle_rad / 2.0;
    let s = half.sin();
    [axis[0] * s, axis[1] * s, axis[2] * s, half.cos()]
}

/// Normalizes a direction to unit length; falls back to the Z axis for a zero or non-finite
/// direction so the engine never divides by zero (the specs validate the input first).
fn unit_or_z(direction: [f64; 3]) -> [f64; 3] {
    let norm = ((direction[0] * direction[0] + direction[1] * direction[1])
        + direction[2] * direction[2])
        .sqrt();
    if norm > 0.0 && norm.is_finite() {
        [
            direction[0] / norm,
            direction[1] / norm,
            direction[2] / norm,
        ]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn degenerate(field: &'static str, message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::InvalidArgument, field, message)
}

/// Maps an element-local point to world through the placement: rotate, then translate.
pub fn placement_to_world(placement: &Placement, local: [f64; 3]) -> [f64; 3] {
    let rotated = apply(&quat_to_matrix(placement.orientation_xyzw), local);
    [
        rotated[0] + placement.translation_mm[0],
        rotated[1] + placement.translation_mm[1],
        rotated[2] + placement.translation_mm[2],
    ]
}

/// Maps a world point into the placement's element-local frame, the exact inverse of
/// [`placement_to_world`]: subtract the translation, then rotate by the transpose.
pub fn placement_to_local(placement: &Placement, world: [f64; 3]) -> [f64; 3] {
    let m = quat_to_matrix(placement.orientation_xyzw);
    let d = [
        world[0] - placement.translation_mm[0],
        world[1] - placement.translation_mm[1],
        world[2] - placement.translation_mm[2],
    ];
    [
        m[0][0] * d[0] + m[1][0] * d[1] + m[2][0] * d[2],
        m[0][1] * d[0] + m[1][1] * d[1] + m[2][1] * d[2],
        m[0][2] * d[0] + m[1][2] * d[1] + m[2][2] * d[2],
    ]
}

/// The placement rotated by `angle_rad` about the world axis through `pivot_mm` along `axis`.
/// The rotation composes on the world side: `R' = Q·R` and `t' = pivot + Q·(t - pivot)`.
pub fn rotate_placement(
    placement: &Placement,
    rotate: &ElementRotate,
) -> Result<Placement, CommandError> {
    rotate.validate()?;
    let axis = unit_or_z(rotate.axis);
    let step = quat_from_axis_angle(axis, rotate.angle_rad);
    let next = Placement {
        translation_mm: {
            let offset = [
                placement.translation_mm[0] - rotate.pivot_mm[0],
                placement.translation_mm[1] - rotate.pivot_mm[1],
                placement.translation_mm[2] - rotate.pivot_mm[2],
            ];
            let turned = beamcraft_engine::solid::rotate_vector(offset, step);
            [
                rotate.pivot_mm[0] + turned[0],
                rotate.pivot_mm[1] + turned[1],
                rotate.pivot_mm[2] + turned[2],
            ]
        },
        orientation_xyzw: quat_normalized(quat_multiply(step, placement.orientation_xyzw)),
    };
    next.validate()?;
    Ok(next)
}

/// The world mirror of `mirror`: the linear part `A` and the offset `c`, with `M(x) = A·x + c`.
fn world_mirror(mirror: &ElementMirror) -> Result<(Mat3, [f64; 3]), CommandError> {
    mirror.validate()?;
    if mirror.normal.iter().all(|v| *v == 0.0) {
        return Err(degenerate("mirror", "the mirror normal is the zero vector"));
    }
    let n = unit_or_z(mirror.normal);
    let a = [
        [
            1.0 - 2.0 * n[0] * n[0],
            -2.0 * n[0] * n[1],
            -2.0 * n[0] * n[2],
        ],
        [
            -2.0 * n[1] * n[0],
            1.0 - 2.0 * n[1] * n[1],
            -2.0 * n[1] * n[2],
        ],
        [
            -2.0 * n[2] * n[0],
            -2.0 * n[2] * n[1],
            1.0 - 2.0 * n[2] * n[2],
        ],
    ];
    let dot = mirror.point_mm[0] * n[0] + mirror.point_mm[1] * n[1] + mirror.point_mm[2] * n[2];
    let c = [2.0 * dot * n[0], 2.0 * dot * n[1], 2.0 * dot * n[2]];
    Ok((a, c))
}

/// The placement of the mirrored element: `R' = A·R·L`, `t' = A·t + c`, where `L` is the local
/// body symmetry (see the module table). The result is validated, so a mirror that would leave
/// the coordinate range is `LIMIT_EXCEEDED`.
pub fn mirror_placement(
    placement: &Placement,
    mirror: &ElementMirror,
    local_symmetry: &Mat3,
) -> Result<Placement, CommandError> {
    let (a, c) = world_mirror(mirror)?;
    let rotation = quat_to_matrix(placement.orientation_xyzw);
    let next = Placement {
        translation_mm: {
            let moved = apply(&a, placement.translation_mm);
            [moved[0] + c[0], moved[1] + c[1], moved[2] + c[2]]
        },
        orientation_xyzw: quat_from_matrix(&multiply(&a, &multiply(&rotation, local_symmetry))),
    };
    next.validate()?;
    Ok(next)
}

/// The plate's local body symmetry: the reflection in the local `z = 0` plane.
pub const PLATE_SYMMETRY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];

/// The straight member's local body symmetry: the reflection across the plane perpendicular to
/// the axis through the local origin. `None` when the path is not exactly two points.
pub fn member_symmetry(axis_points_mm: &[[f64; 3]]) -> Option<Mat3> {
    let (start, end) = (axis_points_mm.first()?, axis_points_mm.get(1)?);
    if axis_points_mm.len() != 2 {
        return None;
    }
    let u = unit_or_z([end[0] - start[0], end[1] - start[1], end[2] - start[2]]);
    Some([
        [
            1.0 - 2.0 * u[0] * u[0],
            -2.0 * u[0] * u[1],
            -2.0 * u[0] * u[2],
        ],
        [
            -2.0 * u[1] * u[0],
            1.0 - 2.0 * u[1] * u[1],
            -2.0 * u[1] * u[2],
        ],
        [
            -2.0 * u[2] * u[0],
            -2.0 * u[2] * u[1],
            1.0 - 2.0 * u[2] * u[2],
        ],
    ])
}

/// The cuts reflected by the local symmetry `L`: reflected points and normals, the kept side
/// unchanged (a reflection maps the kept half-space onto the reflected plane's own side), the
/// record identities untouched.
pub fn reflect_cuts(cuts: &[CutRecord], local_symmetry: &Mat3) -> Vec<CutRecord> {
    cuts.iter()
        .map(|record| CutRecord {
            point_mm: apply(local_symmetry, record.point_mm),
            normal: apply(local_symmetry, record.normal),
            edge: record.edge.clone().map(|edge| EdgeCut {
                end_mm: apply(local_symmetry, edge.end_mm),
                across: apply(local_symmetry, edge.across),
                ..edge
            }),
            ..record.clone()
        })
        .collect()
}

/// The plate's mirrored authored state: the thickness side flips (the solid about the contour
/// plane trades sides; the middle is its own image) and the cuts reflect. The contour, holes
/// and corner treatments are through-thickness or in-plane and stay. A plate with bend
/// records (A10) refuses: the curl of a fold or roll about the mid-plane reflection is not
/// expressible in the authored fields (`UNSUPPORTED_GEOMETRY`).
pub fn mirror_plate_local(plate: &mut AuthoredPlate) -> Result<(), CommandError> {
    if !plate.bends.is_empty() {
        return Err(CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "mirror",
            "a bent plate's folds and rolls have no expressible mirrored curl",
        ));
    }
    plate.thickness_side = match plate.thickness_side {
        Some(PlateSide::Middle) => Some(PlateSide::Middle),
        Some(PlateSide::Bottom) => Some(PlateSide::Top),
        // The absent side reads as the top, so its image is the explicit bottom.
        Some(PlateSide::Top) | None => Some(PlateSide::Bottom),
    };
    plate.cuts = reflect_cuts(&plate.cuts, &PLATE_SYMMETRY);
    Ok(())
}

/// The straight member's mirrored authored state: the path and the cuts reflect, and the
/// section placement is re-encoded for the reversed sweep direction.
///
/// The reversed sweep flips the sweep frame: its across-width axis negates while the height
/// axis and the half turn about the axis stay. The re-encode that makes the rebuilt body the
/// image of the original under the local symmetry (and the placed part the exact world
/// mirror, up to the profile's own height symmetry):
///
/// * the across-width position and its offset stay (the flipped frame already mirrors them);
/// * the depth position flips (front and back trade places, centre stays) and its offset
///   negates, which negates the whole depth shift for every position;
/// * the end offsets stay at their ends (the kernel's net length is asymmetric in them and
///   the reflected path keeps the start anchor);
/// * the roll becomes `pi - roll`, the negated roll composed with the half turn the flipped
///   sweep frame itself applies. Without the half turn the rebuilt section keeps the
///   unflipped across-width profile and a channel renders as a translated copy (issue 562
///   item 4); with it, a height-symmetric section is exact. An omega profile is exact under
///   neither flip, so the patch layer refuses it before this re-encode runs
///   (`UNSUPPORTED_GEOMETRY`, the review on the 1111 batch).
///
/// A polybeam or a curved member refuses: its path has no expressible mirror symmetry
/// (`UNSUPPORTED_GEOMETRY`).
pub fn mirror_member_local(member: &mut AuthoredMember) -> Result<(), CommandError> {
    if member.curved || member.axis_points_mm.len() != 2 {
        return Err(CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "mirror",
            "a polybeam or curved member has no expressible mirrored path",
        ));
    }
    // A04.2 member holes are polygons in a face's own frame; their mirrored placement is not
    // expressible without a face-aware encoding, so a member with hole records refuses.
    if !member.hole_records.is_empty() {
        return Err(CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "mirror",
            "a member with hole records has no expressible mirrored holes",
        ));
    }
    let symmetry = member_symmetry(&member.axis_points_mm)
        .ok_or_else(|| degenerate("mirror", "the member path must have two points"))?;
    member.axis_points_mm = member
        .axis_points_mm
        .iter()
        .map(|p| apply(&symmetry, *p))
        .collect();
    member.cuts = reflect_cuts(&member.cuts, &symmetry);
    if let Some(section) = &mut member.section_placement {
        // The depth side flips: front and back trade places (the centre is its own image) and
        // the offset negates. Together with the kept across-width pair this negates the whole
        // depth shift exactly, whatever the position's half-shift anchor is (`half_shift` of
        // the swapped position complements the old one to the height, so
        // `half_shift(d') - offset' = -(half_shift(d) + offset)` after the kernel's centring).
        // The across-width pair stays: the flipped sweep frame mirrors it already.
        section.depth = match section.depth {
            crate::model::command::SectionDepthPosition::Front => {
                crate::model::command::SectionDepthPosition::Back
            }
            crate::model::command::SectionDepthPosition::Back => {
                crate::model::command::SectionDepthPosition::Front
            }
            crate::model::command::SectionDepthPosition::Centre => {
                crate::model::command::SectionDepthPosition::Centre
            }
        };
        section.depth_offset_mm = -section.depth_offset_mm;
    }
    // The roll re-encode: the reversed sweep's frame applies its own half turn about `Y_m`,
    // and `rot(pi - roll)` is the negated roll composed with that half turn. Without it the
    // rebuilt section keeps the unflipped across-width profile and the mirror renders as a
    // translated copy (issue 562 item 4). The wrap keeps every value inside the roll cap.
    member.roll_rad = Some(
        match member.roll_rad {
            Some(roll) => core::f64::consts::PI - roll,
            None => core::f64::consts::PI,
        }
        .rem_euclid(core::f64::consts::TAU),
    );
    Ok(())
}

/// The placement of array copy `index` (counting from one) of a source placement.
fn stepped_placement(
    source: &Placement,
    step: &ArrayStep,
    index: usize,
) -> Result<Placement, CommandError> {
    match step {
        ArrayStep::Linear {
            direction,
            distances_mm,
        } => {
            let distance: f64 = distances_mm.iter().take(index).sum();
            let [dx, dy, dz] = unit_or_z(*direction);
            let offset = [
                source.translation_mm[0] + dx * distance,
                source.translation_mm[1] + dy * distance,
                source.translation_mm[2] + dz * distance,
            ];
            let next = Placement {
                translation_mm: offset,
                orientation_xyzw: source.orientation_xyzw,
            };
            next.validate()?;
            Ok(next)
        }
        ArrayStep::Polar {
            point_mm,
            axis,
            angle_rad,
        } => {
            // The cumulative angle is derived, not authored input: the step cap bounds one
            // angle, so a sweep past a full turn wraps instead of refusing a valid placement.
            let turns = angle_rad * index as f64;
            let wrapped = turns % core::f64::consts::TAU;
            rotate_placement(
                source,
                &ElementRotate {
                    pivot_mm: *point_mm,
                    axis: *axis,
                    angle_rad: wrapped,
                },
            )
        }
    }
}

/// The array's copy placements, in array order. A copy whose placement
/// leaves the coordinate range refuses the whole array with `LIMIT_EXCEEDED`.
pub fn array_placements(
    source: &Placement,
    step: &ArrayStep,
    count: usize,
) -> Result<Vec<Placement>, CommandError> {
    (1..=count)
        .map(|index| stepped_placement(source, step, index))
        .collect()
}

/// The authored plates of the array: independent duplicates with fresh identities and freshly
/// minted records, each at its stepped placement. A linear array moves the copies; a polar
/// array rotates them about the array axis.
pub fn array_plate_copies(
    source: &AuthoredPlate,
    command: &ArrayElements,
) -> Result<Vec<AuthoredPlate>, CommandError> {
    let placements = array_placements(&source.placement, &command.step, command.new_ids.len())?;
    command
        .new_ids
        .iter()
        .zip(placements)
        .map(|(new_id, placement)| {
            let mut copy = crate::engine::copy::copy_plate(
                source,
                &crate::model::command::CopyElement {
                    source_id: command.source_id,
                    new_id: *new_id,
                    name: command.name.clone(),
                    offset_mm: [0.0; 3],
                },
            )?;
            copy.placement = placement;
            Ok(copy)
        })
        .collect()
}

/// The authored members of the array; see [`array_plate_copies`].
pub fn array_member_copies(
    source: &AuthoredMember,
    command: &ArrayElements,
) -> Result<Vec<AuthoredMember>, CommandError> {
    let placements = array_placements(&source.placement, &command.step, command.new_ids.len())?;
    command
        .new_ids
        .iter()
        .zip(placements)
        .map(|(new_id, placement)| {
            let mut copy = crate::engine::copy::copy_member(
                source,
                &crate::model::command::CopyElement {
                    source_id: command.source_id,
                    new_id: *new_id,
                    name: command.name.clone(),
                    offset_mm: [0.0; 3],
                },
            )?;
            copy.placement = placement;
            Ok(copy)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mirror re-encode of the tests' fixture member.
    fn mirror_member_local(member: &mut AuthoredMember) -> Result<(), CommandError> {
        super::mirror_member_local(member)
    }
    use crate::model::command::{BendRecord, BendSpec, KeepSide};
    use beamcraft_model::id::{ElementId, OpId};

    #[test]
    fn placement_point_maps_are_exact_inverses_under_rotation() {
        // A quarter turn about Z, then a translation: (1,0,0) lands on (10,21,30).
        let h = core::f64::consts::FRAC_1_SQRT_2;
        let placement = Placement {
            translation_mm: [10.0, 20.0, 30.0],
            orientation_xyzw: [0.0, 0.0, h, h],
        };
        let world = placement_to_world(&placement, [1.0, 0.0, 0.0]);
        for (a, e) in world.iter().zip([10.0, 21.0, 30.0]) {
            assert!((a - e).abs() < 1e-12, "{world:?}");
        }
        let local = [123.0, -45.0, 6.0];
        let back = placement_to_local(&placement, placement_to_world(&placement, local));
        for (a, e) in back.iter().zip(local) {
            assert!((a - e).abs() < 1e-9, "{back:?}");
        }
    }

    fn id(n: u8) -> ElementId {
        ElementId::parse(&format!("019a7bf0-0000-7000-8000-0000000000{n:02x}")).unwrap()
    }

    fn rotate(pivot: [f64; 3], axis: [f64; 3], angle: f64) -> ElementRotate {
        ElementRotate {
            pivot_mm: pivot,
            axis,
            angle_rad: angle,
        }
    }

    fn mirror(point: [f64; 3], normal: [f64; 3]) -> ElementMirror {
        ElementMirror {
            point_mm: point,
            normal,
        }
    }

    #[test]
    fn a_quarter_turn_about_z_moves_the_translation_and_turns_the_orientation() {
        let placed = Placement {
            translation_mm: [100.0, 0.0, 5.0],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        };
        let turned = rotate_placement(
            &placed,
            &rotate([0.0; 3], [0.0, 0.0, 1.0], core::f64::consts::FRAC_PI_2),
        )
        .unwrap();
        // The translation turns with the element; Z stays.
        assert!((turned.translation_mm[0]).abs() < 1e-9);
        assert!((turned.translation_mm[1] - 100.0).abs() < 1e-9);
        assert!((turned.translation_mm[2] - 5.0).abs() < 1e-9);
        // The orientation is the quarter turn, up to the sign convention of q and -q.
        let [x, y, z, w] = turned.orientation_xyzw;
        assert!(z.abs() - core::f64::consts::FRAC_1_SQRT_2 < 1e-9);
        assert!(w.abs() - core::f64::consts::FRAC_1_SQRT_2 < 1e-9);
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9);
    }

    #[test]
    fn a_second_quarter_turn_stays_inside_the_unit_quaternion_bound() {
        // An element already at the quarter turn, composed with another quarter turn: the raw
        // Hamilton product has z = `2·(√2/2)²` = 1.0000000000000002 in f64, which the strict
        // stored component bound (DV-LIM-003) must reject as stored data but the rotation step
        // must never produce. The input constants are literals, so the overshoot is exact on
        // every platform regardless of the libm behind the step quaternion.
        let quarter = Placement {
            translation_mm: [0.0, 1000.0, 0.0],
            orientation_xyzw: [
                0.0,
                0.0,
                core::f64::consts::FRAC_1_SQRT_2,
                core::f64::consts::FRAC_1_SQRT_2,
            ],
        };
        let turned = rotate_placement(
            &quarter,
            &rotate([0.0; 3], [0.0, 0.0, 1.0], core::f64::consts::FRAC_PI_2),
        )
        .unwrap();
        Placement::validate_orientation(turned.orientation_xyzw).unwrap();
        let [x, y, z, w] = turned.orientation_xyzw;
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9);
        assert!((z - 1.0).abs() < 1e-9);
        assert!(w.abs() < 1e-9);
        // The translation turns with it: (0, 1000, 0) becomes (-1000, 0, 0).
        assert!((turned.translation_mm[0] + 1000.0).abs() < 1e-6);
        assert!(turned.translation_mm[1].abs() < 1e-6);
    }

    #[test]
    fn a_rotation_about_a_pivot_keeps_the_pivot_fixed() {
        let quarter = 0.25_f64;
        let norm = (0.3 * 0.3 + 0.4 * 0.4 + 0.8 * 0.8 + quarter * quarter).sqrt();
        let placed = Placement {
            translation_mm: [2000.0, -300.0, 40.0],
            orientation_xyzw: [0.3 / norm, 0.4 / norm, 0.8 / norm, quarter / norm],
        };
        let pivot = [1500.0, 0.0, 0.0];
        for angle in [0.5, -1.25, 2.0] {
            let turned = rotate_placement(&placed, &rotate(pivot, [0.0, 1.0, 0.0], angle)).unwrap();
            // The pivot is on the axis: a point at the pivot stays there. The translation two
            // pivot lengths away turns about it, so only the distance is preserved here.
            let d = |p: [f64; 3]| {
                (p[0] - pivot[0]).powi(2) + (p[1] - pivot[1]).powi(2) + (p[2] - pivot[2]).powi(2)
            };
            assert!((d(turned.translation_mm) - d(placed.translation_mm)).abs() < 1e-6);
        }
        turned_zero_axis_refuses(placed);
    }

    fn turned_zero_axis_refuses(placed: Placement) {
        assert_eq!(
            rotate_placement(&placed, &rotate([0.0; 3], [0.0; 3], 1.0))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            rotate_placement(&placed, &rotate([f64::NAN; 3], [0.0, 0.0, 1.0], 1.0))
                .unwrap_err()
                .code,
            ErrorCode::NonFiniteNumber
        );
    }

    #[test]
    fn a_mirror_of_an_identity_placement_mirrors_the_translation_and_flips_the_orientation() {
        let placed = Placement {
            translation_mm: [100.0, 20.0, 30.0],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        };
        let mirrored =
            mirror_placement(&placed, &mirror([0.0; 3], [1.0, 0.0, 0.0]), &PLATE_SYMMETRY).unwrap();
        assert!((mirrored.translation_mm[0] + 100.0).abs() < 1e-9);
        assert!((mirrored.translation_mm[1] - 20.0).abs() < 1e-9);
        assert!((mirrored.translation_mm[2] - 30.0).abs() < 1e-9);
        // The mirrored identity is the X-facing half turn composed with the local flip: the
        // matrix path rebuilds a valid quaternion either way.
        Placement::validate_orientation(mirrored.orientation_xyzw).unwrap();
        // Mirroring twice is the identity.
        let back = mirror_placement(
            &mirrored,
            &mirror([0.0; 3], [1.0, 0.0, 0.0]),
            &PLATE_SYMMETRY,
        )
        .unwrap();
        assert!((back.translation_mm[0] - 100.0).abs() < 1e-6);
        assert!((back.translation_mm[1] - 20.0).abs() < 1e-6);
    }

    #[test]
    fn a_mirror_about_an_offorigin_plane_keeps_plane_points_fixed() {
        let placed = Placement {
            translation_mm: [600.0, 0.0, 0.0],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        };
        // The plane x = 500: a point on it stays, one 100 short of it moves 100 past it.
        let mirrored = mirror_placement(
            &placed,
            &mirror([500.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
            &PLATE_SYMMETRY,
        )
        .unwrap();
        assert!((mirrored.translation_mm[0] - 400.0).abs() < 1e-9);
        let on_plane = mirror_placement(
            &Placement {
                translation_mm: [500.0, 7000.0, -20.0],
                orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
            &mirror([500.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
            &PLATE_SYMMETRY,
        )
        .unwrap();
        assert!((on_plane.translation_mm[0] - 500.0).abs() < 1e-9);
    }

    #[test]
    fn a_zero_mirror_normal_refuses() {
        let placed = Placement::IDENTITY;
        assert_eq!(
            mirror_placement(&placed, &mirror([0.0; 3], [0.0; 3]), &PLATE_SYMMETRY)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            mirror_placement(
                &placed,
                &mirror([f64::NAN, 0.0, 0.0], [1.0, 0.0, 0.0]),
                &PLATE_SYMMETRY
            )
            .unwrap_err()
            .code,
            ErrorCode::NonFiniteNumber
        );
    }

    #[test]
    fn reflected_cuts_keep_their_side_and_identity_and_reflect_their_plane() {
        let record = CutRecord {
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000aa").unwrap(),
            ordinal: 2,
            point_mm: [250.0, 0.0, 7.0],
            normal: [0.0, 0.0, 1.0],
            keep: KeepSide::Negative,
            edge: None,
        };
        let reflected = reflect_cuts(std::slice::from_ref(&record), &PLATE_SYMMETRY);
        assert_eq!(reflected.len(), 1);
        assert_eq!(reflected[0].operation_id, record.operation_id);
        assert_eq!(reflected[0].keep, KeepSide::Negative);
        assert_eq!(reflected[0].point_mm, [250.0, 0.0, -7.0]);
        assert_eq!(reflected[0].normal, [0.0, 0.0, -1.0]);
    }

    #[test]
    fn a_linear_array_steps_the_translation_and_validates_the_range() {
        let step = ArrayStep::Linear {
            direction: [1.0, 0.0, 0.0],
            distances_mm: vec![500.0, 500.0, 750.0],
        };
        let placements = array_placements(&Placement::IDENTITY, &step, 3).unwrap();
        assert_eq!(placements.len(), 3);
        assert_eq!(placements[0].translation_mm, [500.0, 0.0, 0.0]);
        assert_eq!(placements[1].translation_mm, [1000.0, 0.0, 0.0]);
        assert_eq!(placements[2].translation_mm, [1750.0, 0.0, 0.0]);
        // The distances are millimetres whatever the length of the direction vector.
        let long = ArrayStep::Linear {
            direction: [0.0, 4.0, 0.0],
            distances_mm: vec![500.0],
        };
        assert_eq!(
            array_placements(&Placement::IDENTITY, &long, 1).unwrap()[0].translation_mm,
            [0.0, 500.0, 0.0]
        );
        // A copy that leaves the coordinate range refuses the whole array.
        let far = ArrayStep::Linear {
            direction: [1.0, 0.0, 0.0],
            distances_mm: vec![900_000_000.0; 3],
        };
        assert_eq!(
            array_placements(&Placement::IDENTITY, &far, 3)
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
    }

    #[test]
    fn a_polar_array_turns_each_copy_about_the_axis() {
        let step = ArrayStep::Polar {
            point_mm: [0.0; 3],
            axis: [0.0, 0.0, 1.0],
            angle_rad: core::f64::consts::FRAC_PI_2,
        };
        let source = Placement {
            translation_mm: [1000.0, 0.0, 0.0],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        };
        let placements = array_placements(&source, &step, 4).unwrap();
        assert!((placements[0].translation_mm[1] - 1000.0).abs() < 1e-9);
        assert!((placements[1].translation_mm[0] + 1000.0).abs() < 1e-9);
        assert!((placements[3].translation_mm[0] - 1000.0).abs() < 1e-6);
        assert!((placements[3].translation_mm[1]).abs() < 1e-6);
        // A sweep past a full turn is valid: the cumulative angle wraps, it is not capped as
        // authored input would be (5 x 80 degrees would refuse without the wrap).
        let wide = ArrayStep::Polar {
            point_mm: [0.0; 3],
            axis: [0.0, 0.0, 1.0],
            angle_rad: 80.0_f64.to_radians(),
        };
        let placements = array_placements(&source, &wide, 5).unwrap();
        let fifth = &placements[4];
        // 5 x 80 = 400 degrees = 40 degrees past the start.
        let (x, y) = (fifth.translation_mm[0], fifth.translation_mm[1]);
        assert!(
            (x - 1000.0 * 40.0_f64.to_radians().cos()).abs() < 1e-6,
            "{x}"
        );
        assert!(
            (y - 1000.0 * 40.0_f64.to_radians().sin()).abs() < 1e-6,
            "{y}"
        );
    }

    fn plate() -> AuthoredPlate {
        AuthoredPlate {
            id: id(5),
            name: "Plate".into(),
            class: 0,
            contour_points_mm: vec![
                [0.0, 0.0, 0.0],
                [1000.0, 0.0, 0.0],
                [1000.0, 500.0, 0.0],
                [0.0, 500.0, 0.0],
            ],
            thickness_mm: 10.0,
            thickness_side: None,
            corners: Vec::new(),
            placement: Placement::IDENTITY,
            material: None,
            holes_mm: Vec::new(),
            hole_records: Vec::new(),
            cuts: Vec::new(),
            bends: Vec::new(),
        }
    }

    #[test]
    fn a_mirrored_plate_flips_the_side_and_keeps_the_records() {
        let mut source = plate();
        source.cuts = vec![CutRecord {
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000aa").unwrap(),
            ordinal: 0,
            point_mm: [500.0, 0.0, 3.0],
            normal: [0.0, 0.0, 1.0],
            keep: KeepSide::Positive,
            edge: None,
        }];
        mirror_plate_local(&mut source).unwrap();
        // The default top side becomes the explicit bottom; the contour is untouched.
        assert_eq!(source.thickness_side, Some(PlateSide::Bottom));
        assert_eq!(source.contour_points_mm, plate().contour_points_mm);
        assert_eq!(source.cuts[0].point_mm, [500.0, 0.0, -3.0]);
        assert_eq!(source.cuts[0].normal, [0.0, 0.0, -1.0]);
        assert_eq!(source.cuts[0].keep, KeepSide::Positive);
        // The middle side is its own image.
        let mut middle = plate();
        middle.thickness_side = Some(PlateSide::Middle);
        mirror_plate_local(&mut middle).unwrap();
        assert_eq!(middle.thickness_side, Some(PlateSide::Middle));
        // An explicit bottom flips back to the explicit top.
        let mut bottom = plate();
        bottom.thickness_side = Some(PlateSide::Bottom);
        mirror_plate_local(&mut bottom).unwrap();
        assert_eq!(bottom.thickness_side, Some(PlateSide::Top));
        // A bent plate refuses: the fold and roll curl has no expressible mirrored form.
        let mut bent = plate();
        bent.bends = vec![BendRecord {
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000ac").unwrap(),
            spec: BendSpec::Fold {
                a_mm: [250.0, 0.0, 0.0],
                b_mm: [250.0, 500.0, 0.0],
                radius_mm: 5.0,
                angle_rad: 1.2,
            },
        }];
        assert_eq!(
            mirror_plate_local(&mut bent).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
    }

    fn member() -> AuthoredMember {
        use crate::model::command::MemberKind;
        AuthoredMember {
            curved: false,
            id: id(6),
            kind: MemberKind::Beam,
            name: "Beam".into(),
            class: 0,
            axis_points_mm: vec![[0.0; 3], [1000.0, 0.0, 0.0]],
            follow: None,
            profile: beamcraft_model::digest::Sha256::digest(b"profile").unwrap(),
            roll_rad: None,
            section_placement: None,
            placement: Placement::IDENTITY,
            material: None,
            cuts: Vec::new(),
            hole_records: Vec::new(),
        }
    }

    #[test]
    fn a_mirrored_straight_member_reflects_its_path_and_cuts() {
        let mut source = member();
        source.axis_points_mm = vec![[100.0, 0.0, 0.0], [1100.0, 0.0, 0.0]];
        source.cuts = vec![CutRecord {
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000ab").unwrap(),
            ordinal: 0,
            point_mm: [600.0, 0.0, 0.0],
            normal: [1.0, 0.0, 0.0],
            keep: KeepSide::Negative,
            edge: None,
        }];
        mirror_member_local(&mut source).unwrap();
        // The path reflects across the plane through the local origin perpendicular to the
        // axis: the far end goes to the near side.
        assert_eq!(
            source.axis_points_mm,
            vec![[-100.0, 0.0, 0.0], [-1100.0, 0.0, 0.0]]
        );
        assert_eq!(source.cuts[0].point_mm, [-600.0, 0.0, 0.0]);
        assert_eq!(source.cuts[0].normal, [-1.0, 0.0, 0.0]);
        assert_eq!(source.cuts[0].keep, KeepSide::Negative);
    }

    #[test]
    fn a_member_mirror_reencodes_the_section_for_the_reversed_sweep() {
        use crate::model::command::{SectionDepthPosition, SectionPlacement, SectionPlanePosition};
        let mut source = member();
        source.roll_rad = Some(0.4);
        source.section_placement = Some(SectionPlacement {
            plane: SectionPlanePosition::Left,
            plane_offset_mm: 5.0,
            depth: SectionDepthPosition::Centre,
            depth_offset_mm: 3.0,
            start_offset_mm: 100.0,
            end_offset_mm: -50.0,
        });
        mirror_member_local(&mut source).unwrap();
        let section = source.section_placement.unwrap();
        // The net length is asymmetric in the end offsets and the reflected path keeps the
        // start anchor, so the offsets stay at their ends.
        assert_eq!(section.start_offset_mm, 100.0);
        assert_eq!(section.end_offset_mm, -50.0);
        // The sweep frame's X_m flips with the direction and mirrors the across-width pair
        // already, so the authored plane pair stays; the depth side flips and its offset
        // negates: centre + 3 mm becomes centre - 3 mm.
        assert_eq!(section.plane, SectionPlanePosition::Left);
        assert_eq!(section.plane_offset_mm, 5.0);
        assert_eq!(section.depth_offset_mm, -3.0);
        // The roll is defined about the sweep direction, which reverses; the half turn absorbs
        // the flipped sweep frame, so a height-symmetric section rebuilds as the exact local
        // image.
        assert_eq!(source.roll_rad, Some(core::f64::consts::PI - 0.4));
    }

    #[test]
    fn a_mirrored_member_body_is_the_exact_world_mirror_of_the_original() {
        use crate::engine::member::{ProfileInfo, evaluate_member};
        use crate::model::command::{SectionDepthPosition, SectionPlacement, SectionPlanePosition};
        use crate::model::section::{ParametricSection, SectionFamily, SectionShape};
        // Height-symmetric sections mirror exactly: the channel default case of the audit and
        // the re-encode's full path (roll and a shifted section position) over an I section.
        // A height-asymmetric profile (an L, a Z) keeps the documented handedness limit and
        // is not asserted here.
        let cases: Vec<(SectionShape, Option<f64>, bool)> = vec![
            (
                SectionShape::Parametric(
                    ParametricSection::new(
                        SectionFamily::Channel,
                        vec![200.0, 75.0, 6.0, 10.0, 8.0],
                    )
                    .unwrap(),
                ),
                None,
                false,
            ),
            (
                SectionShape::Parametric(
                    ParametricSection::new(
                        SectionFamily::IShape,
                        vec![200.0, 100.0, 6.0, 10.0, 8.0],
                    )
                    .unwrap(),
                ),
                Some(0.4),
                false,
            ),
            (
                SectionShape::Parametric(
                    ParametricSection::new(
                        SectionFamily::IShape,
                        vec![200.0, 100.0, 6.0, 10.0, 8.0],
                    )
                    .unwrap(),
                ),
                None,
                true,
            ),
            (
                SectionShape::Parametric(
                    ParametricSection::new(
                        SectionFamily::IShape,
                        vec![200.0, 100.0, 6.0, 10.0, 8.0],
                    )
                    .unwrap(),
                ),
                Some(0.4),
                true,
            ),
        ];
        for (shape, roll, shifted) in cases {
            let profile = ProfileInfo::Section {
                shape,
                declared_area_mm2: None,
            };
            let world = |m: &AuthoredMember| {
                let solid = evaluate_member(m, profile.clone()).unwrap().solid;
                // Coordinates quantize to a 1e-6 mm grid before sorting: the mirrored build
                // re-derives every vertex through different trigonometry and may differ in the
                // last bits, which must not flip a near-tie in the sorted order.
                let mut out: Vec<[f64; 3]> = solid
                    .vertices()
                    .iter()
                    .map(|v| placement_to_world(&m.placement, *v))
                    .map(|v| {
                        [
                            (v[0] * 1e6).round() / 1e6,
                            (v[1] * 1e6).round() / 1e6,
                            (v[2] * 1e6).round() / 1e6,
                        ]
                    })
                    .collect();
                out.sort_by(|a, b| {
                    a.iter()
                        .zip(b.iter())
                        .map(|(x, y)| x.total_cmp(y))
                        .find(|o| *o != core::cmp::Ordering::Equal)
                        .unwrap_or(core::cmp::Ordering::Equal)
                });
                out
            };
            type WorldMap = fn(&[f64; 3]) -> [f64; 3];
            let mirrors: [([f64; 3], [f64; 3], WorldMap); 2] = [
                ([0.0, 1.0, 0.0], [0.0, 250.0, 0.0], |v: &[f64; 3]| {
                    [v[0], 500.0 - v[1], v[2]]
                }),
                ([0.0, 0.0, 1.0], [0.0, 0.0, 0.0], |v: &[f64; 3]| {
                    [v[0], v[1], -v[2]]
                }),
            ];
            for (normal, plane_point, map) in mirrors {
                let mut original = member();
                original.roll_rad = roll;
                // A non-default section position must survive the re-encode too.
                if shifted {
                    original.section_placement = Some(SectionPlacement {
                        plane: SectionPlanePosition::Left,
                        plane_offset_mm: 5.0,
                        depth: SectionDepthPosition::Centre,
                        depth_offset_mm: 3.0,
                        start_offset_mm: 0.0,
                        end_offset_mm: 0.0,
                    });
                }
                let before = world(&original);
                let patch = crate::model::command::ElementPatch {
                    mirror: Some(crate::model::command::ElementMirror {
                        point_mm: plane_point,
                        normal,
                    }),
                    ..Default::default()
                };
                let mirrored = crate::engine::update::patch_member(&original, &patch).unwrap();
                let after = world(&mirrored);
                let mut expected: Vec<[f64; 3]> = before.iter().map(map).collect();
                expected.sort_by(|a, b| {
                    a.iter()
                        .zip(b.iter())
                        .map(|(x, y)| x.total_cmp(y))
                        .find(|o| *o != core::cmp::Ordering::Equal)
                        .unwrap_or(core::cmp::Ordering::Equal)
                });
                assert_eq!(
                    after.len(),
                    expected.len(),
                    "vertex counts differ for {normal:?}"
                );
                let mut worst = 0.0_f64;
                for (got, want) in after.iter().zip(expected.iter()) {
                    for (g, w) in got.iter().zip(want.iter()) {
                        worst = worst.max((g - w).abs());
                    }
                }
                assert!(
                    worst < 1e-6,
                    "the mirrored body is not the world mirror of the original for {normal:?} (worst {worst} mm)"
                );
            }
        }
    }

    #[test]
    fn a_polybeam_and_a_curved_member_refuse_the_mirror() {
        let mut bent = member();
        bent.axis_points_mm = vec![[0.0; 3], [1000.0, 0.0, 0.0], [1000.0, 500.0, 0.0]];
        assert_eq!(
            mirror_member_local(&mut bent).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
        let mut curved = member();
        curved.curved = true;
        assert_eq!(
            mirror_member_local(&mut curved).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
        // A04.2 member holes have no expressible mirrored placement.
        let mut drilled = member();
        drilled.hole_records = vec![crate::model::command::MemberHoleRecord {
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000ad").unwrap(),
            ordinal: 0,
            kind: crate::model::command::MemberHoleKind::Hole,
            axis_point_mm: [500.0, 20.0, 0.0],
            axis_direction: [0.0, 1.0, 0.0],
            extent: crate::model::command::HoleExtent::Through,
            polygon_mm: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]],
            owner: None,
        }];
        assert_eq!(
            mirror_member_local(&mut drilled).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
    }

    #[test]
    fn the_array_copies_are_independent_duplicates_at_stepped_placements() {
        let command = ArrayElements {
            source_id: id(5),
            name: Some("Rung".into()),
            new_ids: vec![id(6), id(7)],
            step: ArrayStep::Linear {
                direction: [0.0, 1.0, 0.0],
                distances_mm: vec![600.0; 2],
            },
        };
        let copies = array_plate_copies(&plate(), &command).unwrap();
        assert_eq!(copies.len(), 2);
        assert_eq!(copies[0].id, id(6));
        assert_eq!(copies[1].id, id(7));
        assert_eq!(copies[0].placement.translation_mm, [0.0, 600.0, 0.0]);
        assert_eq!(copies[1].placement.translation_mm, [0.0, 1200.0, 0.0]);
        assert_eq!(copies[0].name, "Rung");
        // The copies share the shape inputs and stay independent duplicates.
        assert_eq!(copies[0].contour_points_mm, plate().contour_points_mm);
        assert_eq!(copies[1].contour_points_mm, plate().contour_points_mm);
        let members = array_member_copies(&member(), &command).unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members[1].id, id(7));
        assert_eq!(members[1].placement.translation_mm, [0.0, 1200.0, 0.0]);
    }
}
