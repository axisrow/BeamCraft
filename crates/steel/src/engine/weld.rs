// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A06 welds: the engine's decision on `CreateWeld` (domain vocabulary sections 2.3 and 5.1).
//!
//! A weld is a `connection` element whose one `connects` record names exactly two distinct parts,
//! the main part first. The engine never touches USD: the adapter reads the kinds, membership and
//! labels of the model's elements into a [`Parts`] value, and the decision here is pure, bounded
//! and deterministic. The layer engine re-checks the same rules on the authored candidate, so a
//! defect in either place fails closed.
//!
//! Rules: the identity is free (`DUPLICATE_ID`); both parts exist (`NOT_FOUND`) and are plates,
//! beams or columns (`DV-REL-003`, `INVALID_ARGUMENT`); they are distinct and not the weld itself
//! (`DV-REL-006`, `DV-REL-007`, admitted by the command). The vocabulary also allows an assembly
//! as a `connects` target; a weld joins parts, so this slice refuses it as an unsupported target.
//!
//! The F04 weld assembly amendment: a workshop weld under `assemble = auto` (the default) also
//! joins its parts into one assembly in the same command — a new assembly named after the main
//! part when neither part belongs to one, otherwise the secondary part attaches to the main
//! part's assembly. Parts already in one assembly change nothing beyond the weld; a part in
//! another assembly is a `DEPENDENCY_CONFLICT` that refuses the whole command (`DV-REL-004`, a
//! part belongs to one assembly and is never moved silently). A site weld or `off` never touches
//! assemblies.

use beamcraft_engine::assembly::{Membership, PartKind as MemberKind};
use beamcraft_engine::footprint::Footprint;
use beamcraft_engine::solid::SolidMesh;
use beamcraft_geom::tolerance::{COORDINATE_CAP_MM, DIMENSION_CAP_MM};
use beamcraft_geom::{Frame3, Point3, RigidTransform, Vec3};
use beamcraft_kernel::profile::{Point2, extrude};
use beamcraft_kernel::trimesh::TriMesh;
use beamcraft_model::command::{AttachToAssembly, CommandError};
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use beamcraft_model::limits::{MAX_WELD_LENGTH_MM, MAX_WELD_PATH_POINTS, MIN_WELD_SEGMENT_MM};
use std::collections::BTreeMap;

use crate::model::command::{CreateWeld, WeldAssemble, WeldGeometry, WeldLocation};

/// The kind of an element as far as a weld is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    /// A plate, beam or column: a part a weld can join.
    Part,
    /// An assembly: a valid `connects` target in the vocabulary, not supported for a weld.
    Assembly,
    /// Any other element (a weld, a reference wrapper, unknown content).
    Other,
}

/// The elements of a model and their kinds, membership and labels — the facts the weld decision
/// and the assembly amendment read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parts {
    pub(crate) kinds: BTreeMap<ElementId, PartKind>,
    pub(crate) membership: Membership,
    pub(crate) names: BTreeMap<ElementId, String>,
}

/// The assembly work the weld assembly amendment adds to one workshop weld.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssemblyWork {
    /// A new assembly with this identity and this name (the main part's label): both parts
    /// attach to it and the first part is named as its main part.
    Create {
        /// The new assembly's identity, derived per operation.
        assembly_id: ElementId,
        /// The label of the main part.
        name: String,
    },
    /// The secondary part attaches to the assembly the main part already belongs to; the main
    /// part of that assembly does not change.
    Join {
        /// The assembly the main part belongs to.
        assembly_id: ElementId,
    },
}

/// The decision on one `CreateWeld`: the footprint of the whole command (the weld and, for a
/// workshop weld under the amendment, the assembly step) and the assembly work to author.
#[derive(Debug, Clone, PartialEq)]
pub struct WeldPlan {
    /// The declared footprint of the whole command.
    pub footprint: Footprint,
    /// The assembly work; `None` for a site weld, `off`, or parts already in one assembly.
    pub assembly: Option<AssemblyWork>,
}

fn error(code: ErrorCode, field: &'static str, message: &'static str) -> CommandError {
    CommandError::new(code, field, message)
}

impl Parts {
    /// Records an element. A repeated identity keeps the last kind.
    pub fn insert(&mut self, id: ElementId, kind: PartKind) {
        self.kinds.insert(id, kind);
    }

    /// Records a supported element in the membership index the amendment reads.
    pub fn insert_member(&mut self, id: ElementId, kind: MemberKind) {
        self.membership.insert(id, kind);
    }

    /// Records the `part-of` target of a part.
    pub fn set_parent(&mut self, part: ElementId, assembly: ElementId) {
        self.membership.set_parent(part, assembly);
    }

    /// Records the main part of an assembly (A16.1).
    pub fn set_main_part(&mut self, assembly: ElementId, part: ElementId) {
        self.membership.set_main_part(assembly, part);
    }

    /// Records an element's label.
    pub fn set_name(&mut self, id: ElementId, name: String) {
        self.names.insert(id, name);
    }

    /// The kind of an element, if it is in the model.
    pub fn kind(&self, id: &ElementId) -> Option<PartKind> {
        self.kinds.get(id).copied()
    }

    /// Decides a weld creation under the weld assembly amendment and returns the whole command's
    /// plan. `assembly_id` names the assembly a workshop weld would create; it must be free and
    /// distinct from the weld. Errors leave nothing applied.
    pub fn plan(
        &self,
        command: &CreateWeld,
        assembly_id: ElementId,
    ) -> Result<WeldPlan, CommandError> {
        command.validate_arguments()?;
        if self.kinds.contains_key(&command.new_id) {
            return Err(error(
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
                    return Err(error(
                        ErrorCode::NotFound,
                        field,
                        "the part is not in the head revision",
                    ));
                }
                Some(PartKind::Part) => {}
                Some(PartKind::Assembly) => {
                    return Err(error(
                        ErrorCode::UnsupportedGeometry,
                        field,
                        "a weld joins plates, beams or columns, not assemblies",
                    ));
                }
                Some(PartKind::Other) => {
                    return Err(error(
                        ErrorCode::InvalidArgument,
                        field,
                        "a weld joins plates, beams or columns",
                    ));
                }
            }
        }
        let assembly = self.assembly_work(command, assembly_id)?;
        let mut footprint =
            Footprint::for_weld(command.new_id, [command.main_id, command.secondary_id])?;
        match &assembly {
            None => {}
            Some(AssemblyWork::Create { assembly_id, .. }) => {
                // One new assembly element; both parts attach to it with their `part-of`
                // records, and the first part is named as its main part. The reads of the new
                // assembly's lifecycle and relationships are satisfied by this same
                // transaction's writes, and a concurrent create of the same identity conflicts.
                footprint = footprint.union(Footprint::for_create(*assembly_id, None)?)?;
                footprint =
                    footprint.union(Footprint::for_part_of(command.main_id, &[*assembly_id])?)?;
                footprint = footprint.union(Footprint::for_part_of(
                    command.secondary_id,
                    &[*assembly_id],
                )?)?;
                footprint =
                    footprint.union(Footprint::for_main_part(*assembly_id, command.main_id)?)?;
            }
            Some(AssemblyWork::Join { assembly_id }) => {
                // The secondary part attaches to the main part's assembly: the attach engine
                // decides and declares the reads of the chain above the assembly, and the main
                // part's own membership is read, so a concurrent detach of the main part
                // cannot leave the secondary part in an assembly the main part has left.
                let attach = self.membership.attach(&AttachToAssembly {
                    part_id: command.secondary_id,
                    assembly_id: *assembly_id,
                })?;
                footprint = footprint.union(attach.footprint)?;
                footprint = footprint.union(Footprint::for_membership_read(&[command.main_id])?)?;
            }
        }
        if assembly.is_none()
            && command.weld.location == WeldLocation::Workshop
            && command.assemble == WeldAssemble::Auto
        {
            // Both parts already in one assembly: the weld only. The decision read the parts'
            // membership, so a concurrent attach or detach of either part conflicts instead of
            // welding a stale assembly state (the amendment's negative case 3).
            footprint = footprint.union(Footprint::for_membership_read(&[
                command.main_id,
                command.secondary_id,
            ])?)?;
        }
        Ok(WeldPlan {
            footprint,
            assembly,
        })
    }

    /// The amendment table: what assembly work a workshop weld performs, if any. A refused step
    /// refuses the whole command (`DEPENDENCY_CONFLICT`); nothing is created and no part moves.
    fn assembly_work(
        &self,
        command: &CreateWeld,
        assembly_id: ElementId,
    ) -> Result<Option<AssemblyWork>, CommandError> {
        if command.assemble == WeldAssemble::Off || command.weld.location != WeldLocation::Workshop
        {
            return Ok(None);
        }
        let main_parent = self.membership.parent(&command.main_id);
        let secondary_parent = self.membership.parent(&command.secondary_id);
        match (main_parent, secondary_parent) {
            // Both parts already in one assembly: only the weld is created.
            (Some(a), Some(b)) if a == b => Ok(None),
            // The main part is in an assembly: the secondary part joins it, the main part of
            // that assembly does not change.
            (Some(assembly), None) => Ok(Some(AssemblyWork::Join {
                assembly_id: assembly,
            })),
            // The secondary part is in an assembly and the main part is not: the user detaches
            // first; a part is never moved silently.
            (None, Some(_)) => Err(error(
                ErrorCode::DependencyConflict,
                "secondary_id",
                "the part welded to the main part is a member of an assembly; detach it first",
            )
            .with_rule("DV-REL-004")),
            // Two different assemblies: the same refusal.
            (Some(_), Some(_)) => Err(error(
                ErrorCode::DependencyConflict,
                "secondary_id",
                "the two parts are members of different assemblies; detach them first",
            )
            .with_rule("DV-REL-004")),
            // Neither part is in an assembly: a new assembly named after the main part.
            (None, None) => {
                if assembly_id == command.new_id || self.kinds.contains_key(&assembly_id) {
                    return Err(error(
                        ErrorCode::DuplicateId,
                        "assembly_id",
                        "the assembly identity is not free",
                    ));
                }
                let name = self.names.get(&command.main_id).cloned().ok_or_else(|| {
                    error(
                        ErrorCode::IntegrityError,
                        "main_id",
                        "the main part has no readable label",
                    )
                })?;
                Ok(Some(AssemblyWork::Create { assembly_id, name }))
            }
        }
    }
}

/// The solid of one geometric weld (A15): the sealed mesh of the whole path, its analytic volume
/// and the signature of the inputs the volume was computed from.
#[derive(Debug, Clone, PartialEq)]
pub struct WeldSolid {
    mesh: SolidMesh,
    length_mm: f64,
    volume_mm3: f64,
    shape_signature: ContentDigest,
}

impl WeldSolid {
    /// The sealed mesh of the whole path.
    pub const fn mesh(&self) -> &SolidMesh {
        &self.mesh
    }
    /// Total path length in millimetres.
    pub const fn length_mm(&self) -> f64 {
        self.length_mm
    }
    /// Analytic volume in mm3: the sum of the per-segment certified extrusion volumes, which is
    /// `size^2 / 2 * length` for a fillet weld.
    pub const fn volume_mm3(&self) -> f64 {
        self.volume_mm3
    }
    /// Signature of the shape inputs of the volume.
    pub const fn shape_signature(&self) -> ContentDigest {
        self.shape_signature
    }
}

/// The world length of a polyline, summed over its segments.
pub fn path_length(path: &[[f64; 3]]) -> f64 {
    path.windows(2)
        .map(|pair| match pair {
            [from, to] => {
                let [fx, fy, fz] = from;
                let [tx, ty, tz] = to;
                let (dx, dy, dz) = (tx - fx, ty - fy, tz - fz);
                (dx * dx + dy * dy + dz * dz).sqrt()
            }
            _ => 0.0,
        })
        .sum()
}

/// The reference segment count of a circular weld path (the maintainer decision of 2026-12-13
/// on upstream #769): 32 segments, adapted to the diameter, with at most
/// [`CIRCULAR_WELD_MAX_DEVIATION_MM`] deviation from the circle.
pub const CIRCULAR_WELD_REFERENCE_SEGMENTS: usize = 32;

/// The largest deviation a circular weld path may keep from its true circle, in millimetres
/// (the same decision).
pub const CIRCULAR_WELD_MAX_DEVIATION_MM: f64 = 1.0;

/// The world points of one closed circular weld path (A15) in millimetres: the ring of
/// `diameter_mm` about `centre_mm` in the plane of the two axes, `N + 1` points with the first
/// point repeated last, so the polyline admits as one closed weld path.
///
/// The segment count carries the recorded circular-weld policy: the reference
/// [`CIRCULAR_WELD_REFERENCE_SEGMENTS`] is also the floor, and the diameter grows it to the
/// least count whose inscribed-chord deviation `radius × (1 − cos(π / N))` stays within
/// [`CIRCULAR_WELD_MAX_DEVIATION_MM`]. A ring outside the A15 path admission — a segment below
/// [`MIN_WELD_SEGMENT_MM`], more than [`MAX_WELD_PATH_POINTS`] points, a total length above
/// [`MAX_WELD_LENGTH_MM`] or a point past the coordinate cap — and non-finite or
/// non-orthogonal axes are refused.
pub fn circular_weld_path(
    centre_mm: [f64; 3],
    plane_u_mm: [f64; 3],
    plane_v_mm: [f64; 3],
    diameter_mm: f64,
) -> Result<Vec<[f64; 3]>, CommandError> {
    let invalid = |field: &'static str, message: &'static str| {
        CommandError::new(ErrorCode::InvalidArgument, field, message)
    };
    let capped = |field: &'static str, message: &'static str| {
        CommandError::new(ErrorCode::LimitExceeded, field, message)
    };
    if !diameter_mm.is_finite() || diameter_mm <= 0.0 {
        return Err(invalid(
            "diameter_mm",
            "the weld diameter must be finite and positive",
        ));
    }
    if diameter_mm > DIMENSION_CAP_MM {
        return Err(capped(
            "diameter_mm",
            "the weld diameter is above the dimension cap",
        ));
    }
    let unit = |axis: [f64; 3], field: &'static str| -> Result<[f64; 3], CommandError> {
        if !axis.iter().all(|value| value.is_finite()) {
            return Err(invalid(field, "the weld plane axis must be finite"));
        }
        let squared = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
        if !(squared.is_finite() && squared > 0.0) {
            return Err(invalid(field, "the weld plane axis must be nonzero"));
        }
        let scale = squared.sqrt();
        Ok([axis[0] / scale, axis[1] / scale, axis[2] / scale])
    };
    let u = unit(plane_u_mm, "plane_u_mm")?;
    let v = unit(plane_v_mm, "plane_v_mm")?;
    let dot = u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    if !dot.is_finite() || dot.abs() > 1e-12 {
        return Err(invalid(
            "plane_v_mm",
            "the weld plane axes must be orthogonal",
        ));
    }
    let radius = diameter_mm / 2.0;
    // Below a radius of 0.5 the closed form leaves the `acos` domain; such a ring wants no
    // more segments than the reference floor anyway.
    let needed = if radius < 0.5 {
        0.0
    } else {
        core::f64::consts::PI / (1.0 - 1.0 / radius).acos()
    };
    let mut count = needed.ceil().max(1.0) as usize;
    // The quotient is a rounded one: step up while the bound itself is not met.
    while radius * (1.0 - (core::f64::consts::PI / count as f64).cos())
        > CIRCULAR_WELD_MAX_DEVIATION_MM
    {
        count += 1;
    }
    let count = count.max(CIRCULAR_WELD_REFERENCE_SEGMENTS);
    if count + 1 > MAX_WELD_PATH_POINTS {
        return Err(capped(
            "diameter_mm",
            "the circular weld ring exceeds the weld path point cap",
        ));
    }
    let chord = 2.0 * radius * (core::f64::consts::PI / count as f64).sin();
    if chord < MIN_WELD_SEGMENT_MM {
        return Err(invalid(
            "diameter_mm",
            "the circular weld segments fall below the weld path segment floor",
        ));
    }
    let step = core::f64::consts::TAU / count as f64;
    let mut path = Vec::with_capacity(count + 1);
    for i in 0..=count {
        let (sine, cosine) = (step * i as f64).sin_cos();
        let point = [
            centre_mm[0] + radius * (u[0] * cosine + v[0] * sine),
            centre_mm[1] + radius * (u[1] * cosine + v[1] * sine),
            centre_mm[2] + radius * (u[2] * cosine + v[2] * sine),
        ];
        if !point.iter().all(|value| value.is_finite())
            || point.iter().any(|value| value.abs() > COORDINATE_CAP_MM)
        {
            return Err(capped(
                "centre_mm",
                "the circular weld ring leaves the coordinate cap",
            ));
        }
        path.push(point);
    }
    if path_length(&path) > MAX_WELD_LENGTH_MM {
        return Err(capped(
            "diameter_mm",
            "the circular weld ring is longer than the weld path cap",
        ));
    }
    Ok(path)
}

/// Builds the solid of a fillet weld (A15) along `geometry.path_mm`.
///
/// Every segment carries one right-triangle prism whose legs are the weld size, extruded by the
/// kernel (G05) with its per-segment volume certificate, and placed by a deterministic frame
/// rule: the segment tangent, the reference up axis (Z, then X only when the tangent is nearly
/// vertical) and the perpendicular the up axis projects onto. The volume is analytic by
/// construction: the prism area is `size^2 / 2`, so the whole solid is `size^2 / 2 * length`.
/// Segment treatment at corners is plain butt joins, so the length is exactly the polyline
/// length; mitred corners stay open (they are G12's sweep work, not this slice's).
pub fn solid(size_mm: f64, geometry: &WeldGeometry) -> Result<WeldSolid, CommandError> {
    let unsupported = || {
        CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "path_mm",
            "the weld solid failed the kernel admission",
        )
    };
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    let mut volume = 0.0;
    for pair in geometry.path_mm.windows(2) {
        let [from, to] = pair else {
            continue;
        };
        let [fx, fy, fz] = from;
        let [tx, ty, tz] = to;
        let (dx, dy, dz) = (tx - fx, ty - fy, tz - fz);
        let length = (dx * dx + dy * dy + dz * dz).sqrt();
        if !length.is_finite() || length <= 0.0 {
            return Err(unsupported());
        }
        let tangent = [dx / length, dy / length, dz / length];
        // The reference up axis, falling back to X only for a near-vertical tangent.
        let up = if tangent[2].abs() > 0.999 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let projection = up[0] * tangent[0] + up[1] * tangent[1] + up[2] * tangent[2];
        let n = [
            up[0] - projection * tangent[0],
            up[1] - projection * tangent[1],
            up[2] - projection * tangent[2],
        ];
        let n = Vec3::new(n[0], n[1], n[2])
            .map_err(|_| unsupported())?
            .normalized()
            .map_err(|_| unsupported())?;
        let t = Vec3::new(tangent[0], tangent[1], tangent[2]).map_err(|_| unsupported())?;
        let b = n.cross(t).map_err(|_| unsupported())?;
        let frame = Frame3::try_new(b, n, t).map_err(|_| unsupported())?;
        let transform =
            RigidTransform::from_body_frame(frame, Point3::new(from[0], from[1], from[2]))
                .map_err(|_| unsupported())?;
        // The fillet cross-section: a right triangle with both legs equal to the weld size,
        // extruded along the local +Z by the segment length.
        let outer = [
            Point2 { x: 0.0, y: 0.0 },
            Point2 { x: size_mm, y: 0.0 },
            Point2 { x: 0.0, y: size_mm },
        ];
        let extrusion = extrude(&outer, &[], length).map_err(|_| unsupported())?;
        let placed = TriMesh::from_blob(extrusion.mesh().blob())
            .map_err(|_| unsupported())?
            .placed(&transform)
            .map_err(|_| unsupported())?;
        volume += extrusion.volume_mm3();
        let offset = vertices.len() as u32;
        vertices.extend(placed.vertices().iter().copied());
        for triangle in placed.triangles() {
            triangles.push([
                triangle[0] + offset,
                triangle[1] + offset,
                triangle[2] + offset,
            ]);
        }
    }
    let merged = TriMesh::from_buffers(&vertices, &triangles).map_err(|_| unsupported())?;
    let mesh = SolidMesh::composed(&merged, volume).ok_or_else(unsupported)?;
    Ok(WeldSolid {
        mesh,
        length_mm: path_length(&geometry.path_mm),
        volume_mm3: volume,
        shape_signature: signature(size_mm, geometry)?,
    })
}

/// The signature of the inputs a weld solid's volume was computed from.
fn signature(size_mm: f64, geometry: &WeldGeometry) -> Result<ContentDigest, CommandError> {
    let mut bytes = Vec::with_capacity(64 + geometry.path_mm.len() * 24);
    bytes.extend_from_slice(b"BeamCraft/A15/WeldSolid/v1\0");
    bytes.extend_from_slice(&beamcraft_geom::canonical_f64_bytes(size_mm).map_err(|_| {
        CommandError::new(
            ErrorCode::NonFiniteNumber,
            "size_mm",
            "weld size must be finite",
        )
        .with_rule("DV-ATTR-003")
    })?);
    for point in &geometry.path_mm {
        for coordinate in point {
            bytes.extend_from_slice(&beamcraft_geom::canonical_f64_bytes(*coordinate).map_err(
                |_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "path_mm",
                        "a weld path point must be finite",
                    )
                    .with_rule("DV-ATTR-003")
                },
            )?);
        }
    }
    Sha256::digest(&bytes)
        .map_err(|_| CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::command::{WeldLocation, WeldSide, WeldSpec, WeldType};
    use beamcraft_engine::footprint::{Entry, Group, Target};

    fn id(n: u32) -> ElementId {
        ElementId::parse(&format!("019a7bf0-0000-7000-8000-0000004{n:05}")).unwrap()
    }

    fn command(main: u32, secondary: u32) -> CreateWeld {
        CreateWeld {
            new_id: id(9),
            name: "W".into(),
            main_id: id(main),
            secondary_id: id(secondary),
            weld: WeldSpec {
                weld_type: WeldType::Fillet,
                size_mm: 5.0,
                location: WeldLocation::Site,
                side: WeldSide::Other,
            },
            geometry: None,
            assemble: WeldAssemble::Auto,
        }
    }

    fn workshop(main: u32, secondary: u32) -> CreateWeld {
        CreateWeld {
            weld: WeldSpec {
                location: WeldLocation::Workshop,
                ..command(main, secondary).weld
            },
            ..command(main, secondary)
        }
    }

    fn parts() -> Parts {
        let mut parts = Parts::default();
        parts.insert(id(1), PartKind::Part);
        parts.insert(id(2), PartKind::Part);
        parts.insert(id(3), PartKind::Assembly);
        parts.insert(id(4), PartKind::Other);
        parts
    }

    /// A model of the amendment cases: plates `1`, `2` and `6`, the assembly `3` whose main
    /// part is plate `1` and that also holds plate `2`, and one unrelated assembly `7`.
    fn assembled_parts() -> Parts {
        let mut parts = parts();
        parts.insert(id(6), PartKind::Part);
        parts.insert(id(7), PartKind::Assembly);
        parts.set_name(id(1), "P1".into());
        parts.set_name(id(2), "P2".into());
        parts.set_name(id(6), "P6".into());
        for part in [id(1), id(2), id(6)] {
            parts.insert_member(part, MemberKind::Plate);
        }
        parts.insert_member(id(3), MemberKind::Assembly);
        parts.insert_member(id(7), MemberKind::Assembly);
        parts.set_parent(id(1), id(3));
        parts.set_parent(id(2), id(3));
        parts.set_main_part(id(3), id(1));
        parts.set_name(id(3), "Frame".into());
        parts.set_name(id(7), "Other".into());
        parts
    }

    fn entry(target: ElementId, group: Group) -> Entry {
        Entry {
            target: Target::Element(target),
            group,
        }
    }

    #[test]
    fn a_site_weld_reads_both_parts_and_writes_only_itself() {
        let plan = parts().plan(&command(1, 2), id(8)).unwrap();
        assert_eq!(plan.assembly, None);
        let footprint = &plan.footprint;
        for part in [id(1), id(2)] {
            let lifecycle = entry(part, Group::Lifecycle);
            assert!(footprint.reads().contains(&lifecycle));
            assert!(
                !footprint
                    .writes()
                    .iter()
                    .any(|e| e.target == lifecycle.target)
            );
        }
        assert_eq!(footprint.writes().len(), 7);
        assert!(
            footprint
                .writes()
                .iter()
                .all(|e| e.target == Target::Element(id(9)))
        );
    }

    #[test]
    fn missing_wrong_kind_and_taken_identities_are_refused() {
        let parts = parts();
        let code = |c: CreateWeld| parts.plan(&c, id(8)).unwrap_err().code;
        assert_eq!(code(command(1, 7)), ErrorCode::NotFound);
        assert_eq!(code(command(3, 1)), ErrorCode::UnsupportedGeometry);
        assert_eq!(code(command(1, 4)), ErrorCode::InvalidArgument);
        assert_eq!(code(command(1, 1)), ErrorCode::InvalidArgument);
        let taken = CreateWeld {
            new_id: id(4),
            ..command(1, 2)
        };
        assert_eq!(code(taken), ErrorCode::DuplicateId);
    }

    #[test]
    fn a_workshop_weld_of_two_free_parts_creates_one_named_assembly() {
        let mut parts = parts();
        parts.set_name(id(1), "P1".into());
        parts.set_name(id(2), "P2".into());
        for part in [id(1), id(2)] {
            parts.insert_member(part, MemberKind::Plate);
        }
        let plan = parts.plan(&workshop(1, 2), id(8)).unwrap();
        assert_eq!(
            plan.assembly,
            Some(AssemblyWork::Create {
                assembly_id: id(8),
                name: "P1".into(),
            })
        );
        // The weld's seven groups, the assembly's seven, and one relationship write per part.
        assert_eq!(plan.footprint.writes().len(), 16);
        for (target, group) in [
            (id(8), Group::Lifecycle),
            (id(8), Group::Label),
            (id(1), Group::Relationship),
            (id(2), Group::Relationship),
        ] {
            assert!(plan.footprint.writes().contains(&entry(target, group)));
        }
        // A concurrent change of either part's membership conflicts: their relationships are read.
        for part in [id(1), id(2)] {
            assert!(
                plan.footprint
                    .reads()
                    .contains(&entry(part, Group::Relationship))
            );
            assert!(
                plan.footprint
                    .conflicts_with(&Footprint::for_part_of(part, &[]).unwrap())
            );
        }
    }

    #[test]
    fn a_workshop_weld_of_a_second_part_attaches_it_to_the_main_parts_assembly() {
        let plan = assembled_parts().plan(&workshop(1, 6), id(8)).unwrap();
        assert_eq!(
            plan.assembly,
            Some(AssemblyWork::Join { assembly_id: id(3) })
        );
        // The weld's own groups and the third part's relationship; the assembly and its main
        // part are not written.
        assert_eq!(plan.footprint.writes().len(), 8);
        assert!(
            plan.footprint
                .writes()
                .contains(&entry(id(6), Group::Relationship))
        );
        assert!(
            !plan
                .footprint
                .writes()
                .contains(&entry(id(3), Group::Relationship))
        );
        // A concurrent membership change of the third part, of the assembly, or of the main
        // part conflicts: the join decides from the main part's membership too.
        for target in [id(6), id(3), id(1)] {
            assert!(
                plan.footprint
                    .reads()
                    .contains(&entry(target, Group::Relationship))
            );
        }
        // The amendment's negative case 3: a concurrent membership write of either named part
        // conflicts with the whole command.
        for part in [id(1), id(6)] {
            assert!(
                plan.footprint
                    .conflicts_with(&Footprint::for_part_of(part, &[]).unwrap())
            );
        }
    }

    #[test]
    fn a_weld_of_two_parts_already_in_one_assembly_creates_only_the_weld() {
        let parts = assembled_parts();
        let plan = parts.plan(&workshop(1, 2), id(8)).unwrap();
        assert_eq!(plan.assembly, None);
        // Only the weld's own groups are written.
        assert_eq!(plan.footprint.writes().len(), 7);
        assert!(
            plan.footprint
                .writes()
                .iter()
                .all(|e| e.target == Target::Element(id(9)))
        );
        // The decision read the parts' membership: a concurrent attach or detach of either
        // part conflicts instead of welding a stale assembly state.
        for part in [id(1), id(2)] {
            assert!(
                plan.footprint
                    .reads()
                    .contains(&entry(part, Group::Relationship))
            );
            assert!(
                plan.footprint
                    .conflicts_with(&Footprint::for_part_of(part, &[]).unwrap())
            );
        }
        // Off and site keep the bare weld footprint: no membership reads there.
        let off = CreateWeld {
            assemble: WeldAssemble::Off,
            ..workshop(1, 2)
        };
        let plan = parts.plan(&off, id(8)).unwrap();
        assert_eq!(
            plan.footprint,
            Footprint::for_weld(id(9), [id(1), id(2)]).unwrap()
        );
    }

    #[test]
    fn a_site_weld_and_off_never_touch_assemblies() {
        let parts = assembled_parts();
        // Site: even two free parts build nothing.
        let site = parts.plan(&command(1, 6), id(8)).unwrap();
        assert_eq!(site.assembly, None);
        assert_eq!(
            site.footprint,
            Footprint::for_weld(id(9), [id(1), id(6)]).unwrap()
        );
        // Off: a workshop weld of two free parts builds nothing either.
        let off = CreateWeld {
            assemble: WeldAssemble::Off,
            ..workshop(1, 6)
        };
        let plan = parts.plan(&off, id(8)).unwrap();
        assert_eq!(plan.assembly, None);
        assert_eq!(
            plan.footprint,
            Footprint::for_weld(id(9), [id(1), id(6)]).unwrap()
        );
    }

    #[test]
    fn a_conflicting_membership_refuses_the_whole_command() {
        // The secondary part is in an assembly and the main part is not.
        let mut joined = parts();
        for part in [id(1), id(2)] {
            joined.insert_member(part, MemberKind::Plate);
            joined.set_name(part, "P".into());
        }
        joined.insert_member(id(3), MemberKind::Assembly);
        joined.set_parent(id(2), id(3));
        assert_eq!(
            joined.plan(&workshop(1, 2), id(8)).unwrap_err().code,
            ErrorCode::DependencyConflict
        );
        // The parts are in two different assemblies.
        let mut split = parts();
        for part in [id(1), id(2)] {
            split.insert_member(part, MemberKind::Plate);
            split.set_name(part, "P".into());
        }
        for assembly in [id(3), id(7)] {
            split.insert_member(assembly, MemberKind::Assembly);
        }
        split.set_parent(id(1), id(3));
        split.set_parent(id(2), id(7));
        assert_eq!(
            split.plan(&workshop(1, 2), id(8)).unwrap_err().code,
            ErrorCode::DependencyConflict
        );
    }

    #[test]
    fn the_assembly_identity_must_be_free_and_distinct_from_the_weld() {
        let mut parts = parts();
        for part in [id(1), id(2)] {
            parts.insert_member(part, MemberKind::Plate);
            parts.set_name(part, "P".into());
        }
        let weld_is_assembly = parts.plan(&workshop(1, 2), id(9)).unwrap_err().code;
        assert_eq!(weld_is_assembly, ErrorCode::DuplicateId);
        let taken = CreateWeld {
            new_id: id(9),
            ..workshop(1, 2)
        };
        parts.insert(id(8), PartKind::Part);
        assert_eq!(
            parts.plan(&taken, id(8)).unwrap_err().code,
            ErrorCode::DuplicateId
        );
    }

    fn geometry(path: &[[f64; 3]]) -> WeldGeometry {
        WeldGeometry {
            path_mm: path.to_vec(),
            symbol: crate::model::command::WeldSymbol {
                all_around: false,
                contour: crate::model::command::WeldContour::None,
            },
        }
    }

    #[test]
    fn a_fillet_solid_volume_is_half_the_size_squared_times_the_length() {
        // One straight segment: the prism area is size^2/2, so V = s^2/2 * L exactly.
        let straight = solid(6.0, &geometry(&[[0.0; 3], [100.0, 0.0, 0.0]])).unwrap();
        assert_eq!(straight.length_mm(), 100.0);
        assert_eq!(straight.volume_mm3(), 0.5 * 36.0 * 100.0);
        assert!(straight.mesh().vertices().len() >= 6);
        // The same size along a rotated, placed segment keeps the analytic area-length volume
        // (compared within a relative 1e-12: the length is irrational here).
        let lifted = solid(6.0, &geometry(&[[10.0, 20.0, 30.0], [40.0, 75.0, 110.0]])).unwrap();
        let expected = 0.5 * 36.0 * (30.0f64.powi(2) + 55.0f64.powi(2) + 80.0f64.powi(2)).sqrt();
        assert!(
            (lifted.volume_mm3() - expected).abs() <= expected.abs() * 1e-12,
            "{} vs {}",
            lifted.volume_mm3(),
            expected
        );
    }

    #[test]
    fn a_polyline_solid_sums_the_segment_volumes_and_keeps_the_full_length() {
        let path = [
            [0.0; 3],
            [100.0, 0.0, 0.0],
            [100.0, 50.0, 0.0],
            [100.0, 50.0, 25.0],
        ];
        let bent = solid(8.0, &geometry(&path)).unwrap();
        assert_eq!(bent.length_mm(), 175.0);
        assert_eq!(bent.volume_mm3(), 0.5 * 64.0 * 175.0);
        // One 3-vertex cross-section ring per path point.
        assert_eq!(bent.mesh().vertices().len(), 18);
    }

    #[test]
    fn a_degenerate_or_nonfinite_segment_is_refused_by_the_kernel_admission() {
        // The command validation refuses these first; the builder still fails closed.
        assert_eq!(
            solid(6.0, &geometry(&[[0.0; 3], [0.0; 3]]))
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        assert_eq!(
            solid(6.0, &geometry(&[[0.0; 3], [f64::NAN, 0.0, 0.0]]))
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        assert!(solid(6.0, &geometry(&[[0.0; 3], [0.0, 10.0, 0.0]])).is_ok());
    }

    #[test]
    fn the_solid_signature_binds_the_size_and_the_whole_path() {
        let base = solid(6.0, &geometry(&[[0.0; 3], [100.0, 0.0, 0.0]])).unwrap();
        let same = solid(6.0, &geometry(&[[0.0; 3], [100.0, 0.0, 0.0]])).unwrap();
        assert_eq!(base.shape_signature(), same.shape_signature());
        let bigger = solid(8.0, &geometry(&[[0.0; 3], [100.0, 0.0, 0.0]])).unwrap();
        let moved = solid(6.0, &geometry(&[[1.0, 0.0, 0.0], [101.0, 0.0, 0.0]])).unwrap();
        assert_ne!(base.shape_signature(), bigger.shape_signature());
        assert_ne!(base.shape_signature(), moved.shape_signature());
        assert_eq!(path_length(&[[0.0; 3], [3.0, 4.0, 0.0]]), 5.0);
    }

    /// The exact deviation of an `N`-segment inscribed ring from its circle.
    fn ring_deviation(radius: f64, segments: usize) -> f64 {
        radius * (1.0 - (std::f64::consts::PI / segments as f64).cos())
    }

    #[test]
    fn a_circular_weld_keeps_the_reference_segments_and_the_1_mm_bound() {
        // The reference count is the floor: a typical CHS diameter and a small one both keep
        // 32 segments, and the 32-gon deviation stays far inside the 1 mm bound.
        for diameter in [219.0, 50.0] {
            let ring =
                circular_weld_path([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], diameter).unwrap();
            assert_eq!(
                ring.len(),
                CIRCULAR_WELD_REFERENCE_SEGMENTS + 1,
                "{diameter}"
            );
            let first = &ring[0];
            let last = &ring[ring.len() - 1];
            assert!(
                first
                    .iter()
                    .zip(last.iter())
                    .all(|(a, b)| (a - b).abs() <= 1e-9),
                "{diameter}: {first:?} vs {last:?}"
            );
            assert!(
                ring_deviation(diameter / 2.0, CIRCULAR_WELD_REFERENCE_SEGMENTS)
                    <= CIRCULAR_WELD_MAX_DEVIATION_MM,
                "{diameter}"
            );
        }
    }

    #[test]
    fn a_large_diameter_grows_the_ring_to_the_least_count_the_bound_holds() {
        // R 1500: the reference 32-gon deviates 7.2 mm, so the diameter grows the ring to the
        // least count whose inscribed deviation stays within 1 mm.
        let diameter = 3000.0;
        let radius = diameter / 2.0;
        let small = ring_deviation(radius, CIRCULAR_WELD_REFERENCE_SEGMENTS);
        assert!(small > CIRCULAR_WELD_MAX_DEVIATION_MM, "{small}");
        let ring =
            circular_weld_path([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], diameter).unwrap();
        let count = ring.len() - 1;
        assert!(count > CIRCULAR_WELD_REFERENCE_SEGMENTS, "{count}");
        assert!(
            ring_deviation(radius, count) <= CIRCULAR_WELD_MAX_DEVIATION_MM,
            "{count}"
        );
        assert!(
            ring_deviation(radius, count - 1) > CIRCULAR_WELD_MAX_DEVIATION_MM,
            "{count}"
        );
        // The points sit on the circle and the ring closes on the first point.
        for point in &ring {
            let distance = (point[0] * point[0] + point[1] * point[1]).sqrt();
            assert!((distance - radius).abs() <= 1e-9, "{point:?}");
        }
    }

    #[test]
    fn the_circular_ring_admits_as_a_weld_path_and_builds_the_certified_solid() {
        // Weld placement runs on the faceted ring: the generated polyline passes the A15
        // segment floor and the solid along it keeps the analytic area-length volume.
        let ring = circular_weld_path([10.0, 20.0, 30.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 219.0)
            .unwrap();
        for pair in ring.windows(2) {
            let [from, to] = pair else {
                continue;
            };
            let (dx, dy, dz) = (to[0] - from[0], to[1] - from[1], to[2] - from[2]);
            let length = (dx * dx + dy * dy + dz * dz).sqrt();
            assert!(length >= MIN_WELD_SEGMENT_MM, "{length}");
        }
        let placed = solid(8.0, &geometry(&ring)).unwrap();
        let expected = 0.5 * 64.0 * path_length(&ring);
        assert!(
            (placed.volume_mm3() - expected).abs() <= expected.abs() * 1e-12,
            "{} vs {expected}",
            placed.volume_mm3()
        );
        // One 6-vertex prism per segment; a closed ring of N segments does not share rings.
        assert_eq!(placed.mesh().vertices().len(), 6 * (ring.len() - 1));
    }

    #[test]
    fn a_circular_weld_refuses_bad_inputs_and_cap_breaches() {
        assert_eq!(
            circular_weld_path([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.0)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            circular_weld_path([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], f64::NAN)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            circular_weld_path([0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], 219.0)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // R 250 m: the 1 mm bound needs more segments than the path point cap holds.
        assert_eq!(
            circular_weld_path([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 500_000.0)
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
        // R 200 m fits the point cap but the ring is longer than the path length cap.
        assert_eq!(
            circular_weld_path([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 400_000.0)
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
    }
}
