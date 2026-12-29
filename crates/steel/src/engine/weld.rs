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
//! assemblies. Deleting a workshop weld undoes that step: the parts that no other workshop weld
//! still joins to the main part leave the assembly ([`Parts::unweld`]).

use beamcraft_engine::assembly::{Membership, PartKind as MemberKind};
use beamcraft_engine::element::ElementKind;
use beamcraft_engine::footprint::Footprint;
use beamcraft_engine::scene::SceneElement;
use beamcraft_engine::solid::SolidMesh;
use beamcraft_geom::tolerance::{COORDINATE_CAP_MM, DIMENSION_CAP_MM};
use beamcraft_geom::{Frame3, Point3, RigidTransform, Translation3, Vec3};
use beamcraft_kernel::profile::{Point2, extrude};
use beamcraft_kernel::trimesh::TriMesh;
use beamcraft_model::command::{AttachToAssembly, CommandError, ExplodeAssembly};
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use beamcraft_model::limits::{MAX_WELD_LENGTH_MM, MAX_WELD_PATH_POINTS, MIN_WELD_SEGMENT_MM};
use std::collections::{BTreeMap, BTreeSet};

use super::weld_groove;
use super::weld_joint::{across, tangent, validate_weld_grooves, validate_weld_runs};
use crate::model::command::{
    CreateWeld, WeldAssemble, WeldGroove, WeldLocation, WeldRun, WeldSpec,
};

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

/// What deleting a workshop weld does to the assembly of its two parts.
#[derive(Debug, Clone, PartialEq)]
pub struct Unweld {
    /// The assembly both parts were in.
    pub assembly: ElementId,
    /// The parts that leave it, in identity order.
    pub leaving: Vec<ElementId>,
    /// The assembly the leaving parts form when workshop welds still join them to each other,
    /// with its main part. `None` for a single part, which becomes loose.
    pub regroup: Option<(AssemblyWork, ElementId)>,
    /// The members released because the assembly is dissolved: at most one was left. `None` when
    /// the assembly stays.
    pub dissolved: Option<Vec<ElementId>>,
    /// The declared footprint of this step.
    pub footprint: Footprint,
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
        let parts = [command.main_id, command.secondary_id];
        let mut footprint = Footprint::for_weld(command.new_id, parts)?;
        if command.geometry.is_some() {
            footprint = footprint.union(Footprint::for_weld_line(&parts)?)?;
        }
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

    /// Decides what deleting a workshop weld between `main` and `secondary` does to their assembly.
    /// `others` are the part pairs of the workshop welds that stay. The parts that are no longer
    /// joined to the side of the assembly's main part leave it; members without a weld are not
    /// touched. `None` when the parts share no assembly or other welds still join them.
    pub fn unweld(
        &self,
        main: ElementId,
        secondary: ElementId,
        others: &[(ElementId, ElementId)],
        new_assembly: ElementId,
    ) -> Result<Option<Unweld>, CommandError> {
        let Some(assembly) = self.membership.parent(&main) else {
            return Ok(None);
        };
        if self.membership.parent(&secondary) != Some(assembly) {
            return Ok(None);
        }
        let members = self.membership.parts(&assembly);
        let mut joined: BTreeMap<ElementId, Vec<ElementId>> = BTreeMap::new();
        for (a, b) in others {
            if members.binary_search(a).is_ok() && members.binary_search(b).is_ok() {
                joined.entry(*a).or_default().push(*b);
                joined.entry(*b).or_default().push(*a);
            }
        }
        let side = |start: ElementId| {
            let mut seen = BTreeSet::from([start]);
            let mut open = vec![start];
            while let Some(part) = open.pop() {
                for next in joined.get(&part).into_iter().flatten() {
                    if seen.insert(*next) {
                        open.push(*next);
                    }
                }
            }
            seen
        };
        let welded = side(secondary);
        if welded.contains(&main) {
            return Ok(None);
        }
        let holds_main = |parts: &BTreeSet<ElementId>| {
            self.membership
                .main_part(&assembly)
                .is_some_and(|part| parts.contains(&part))
        };
        let (leaving, first) = if holds_main(&welded) {
            (side(main), main)
        } else {
            (welded, secondary)
        };
        let mut footprint = Footprint::for_membership_read(&members)?;
        let regroup = if leaving.len() > 1 {
            if self.kinds.contains_key(&new_assembly) {
                return Err(error(
                    ErrorCode::DuplicateId,
                    "assembly_id",
                    "the assembly identity is not free",
                ));
            }
            let name = self.names.get(&first).cloned().ok_or_else(|| {
                error(
                    ErrorCode::IntegrityError,
                    "target_id",
                    "a welded part has no readable label",
                )
            })?;
            footprint = footprint
                .union(Footprint::for_create(new_assembly, None)?)?
                .union(Footprint::for_main_part(new_assembly, first)?)?;
            Some((
                AssemblyWork::Create {
                    assembly_id: new_assembly,
                    name,
                },
                first,
            ))
        } else {
            None
        };
        let chain: &[ElementId] = if regroup.is_some() {
            &[new_assembly]
        } else {
            &[]
        };
        for part in &leaving {
            footprint = footprint.union(Footprint::for_part_of(*part, chain)?)?;
        }
        let left: Vec<ElementId> = members
            .iter()
            .filter(|part| !leaving.contains(part))
            .copied()
            .collect();
        // One part alone is no assembly. A nested one stays: its parent decides about it.
        let dissolved = if left.len() <= 1 && self.membership.parent(&assembly).is_none() {
            let explode = self.membership.explode(&ExplodeAssembly {
                assembly_id: assembly,
            })?;
            footprint = footprint.union(explode.footprint)?;
            Some(left)
        } else {
            None
        };
        Ok(Some(Unweld {
            assembly,
            leaving: leaving.into_iter().collect(),
            regroup,
            dissolved,
            footprint,
        }))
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
    /// `size^2 / 2 * length` for a fillet weld in a right corner and the area of the groove times
    /// the length for a groove weld.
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

/// Builds the solid of a weld (A15) along its runs.
///
/// Every segment carries one prism extruded by the kernel (G05) with its volume certificate. The
/// cross-section lies on the two stored directions of the segment: a fillet weld is the triangle
/// between two legs of the weld size, a groove weld the filled groove, which overlaps the metal
/// of the parts: they are not cut. Segments meet as plain butt joins, so the length is exactly the length
/// of the runs; mitred corners stay open.
pub fn solid(spec: &WeldSpec, runs: &[WeldRun]) -> Result<WeldSolid, CommandError> {
    built(spec, runs, 0.0)
}

/// How far the drawn face and the free ends of a groove weld stand out of the parts, in
/// millimetres. They lie in the surfaces of the parts, and two faces at one depth tear the picture.
const GROOVE_FACE_LIFT_MM: f64 = 0.05;

/// The weld as a view draws it, in world millimetres at the identity pose: the face and the free
/// ends of a groove weld are raised a hair out of the surfaces of the parts.
pub fn scene_element(
    id: ElementId,
    spec: &WeldSpec,
    runs: &[WeldRun],
) -> Result<SceneElement, CommandError> {
    let lift = if spec.weld_type.is_groove() {
        GROOVE_FACE_LIFT_MM
    } else {
        0.0
    };
    let solid = built(spec, runs, lift)?;
    let identity = Translation3::new(0.0, 0.0, 0.0)
        .map_err(|_| error(ErrorCode::NonFiniteNumber, "placement", "unreachable"))?;
    Ok(SceneElement::new(
        id,
        ElementKind::Connection,
        identity,
        solid.mesh().scene_mesh(),
    ))
}

/// The corners of the cross-section of one segment along its two directions, before they are
/// placed; `None` for a weld without the dimensions of its type.
fn section(spec: &WeldSpec, placed: Option<&WeldGroove>, lift_mm: f64) -> Option<Vec<[f64; 2]>> {
    match (&spec.groove, placed) {
        (None, None) => {
            let size = spec.size_mm?;
            Some(vec![[0.0, 0.0], [size, 0.0], [0.0, size]])
        }
        (Some(groove), Some(placed)) => Some(
            weld_groove::section(spec.weld_type, groove, placed)
                .into_iter()
                .map(|[across, deep]| [across, deep - lift_mm])
                .collect(),
        ),
        _ => None,
    }
}

/// The corners of one segment as the mesh keeps them, in float32; `None` when two of them become
/// one point there.
///
/// Neighbouring segments compute their common corner separately and differ in the last bits. The
/// rounding here makes it one point, which the check of the whole mesh would otherwise report as
/// a loss of vertices.
fn stored_vertices(vertices: &[[f64; 3]]) -> Option<Vec<[f64; 3]>> {
    let stored: Vec<[f64; 3]> = vertices
        .iter()
        .map(|vertex| vertex.map(|v| f64::from(v as f32) + 0.0))
        .collect();
    let distinct = |points: &[[f64; 3]]| {
        points
            .iter()
            .map(|point| point.map(|v| (v + 0.0).to_bits()))
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    };
    (distinct(&stored) == distinct(vertices)).then_some(stored)
}

/// The points of a run with its free ends moved out by `lift_mm`; a closed run has none.
fn lengthened(points: &[[f64; 3]], lift_mm: f64) -> Vec<[f64; 3]> {
    let mut moved = points.to_vec();
    if let ([first, second, ..], [.., before, last]) = (points, points)
        && lift_mm > 0.0
        && path_length(&[*first, *last]) > MIN_WELD_SEGMENT_MM
    {
        let out = |from: [f64; 3], to: [f64; 3]| {
            tangent(from, to).map_or(to, |way| super::weld_joint::along(to, way, lift_mm))
        };
        let ends = [out(*second, *first), out(*before, *last)];
        if let Some(point) = moved.first_mut() {
            *point = ends[0];
        }
        if let Some(point) = moved.last_mut() {
            *point = ends[1];
        }
    }
    moved
}

fn built(spec: &WeldSpec, runs: &[WeldRun], lift_mm: f64) -> Result<WeldSolid, CommandError> {
    let unsupported = || {
        CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "path_mm",
            "the weld solid failed the kernel admission",
        )
    };
    validate_weld_grooves(spec.weld_type, runs)?;
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    let mut volume = 0.0;
    for run in runs {
        let points = lengthened(&run.points_mm, lift_mm);
        for (at, (pair, legs)) in points.windows(2).zip(&run.legs).enumerate() {
            let &[from, to] = pair else {
                continue;
            };
            let corners = section(spec, run.grooves.get(at), lift_mm).ok_or_else(unsupported)?;
            let along = tangent(from, to).ok_or_else(unsupported)?;
            let [first, second] = *legs;
            let first = across(first, along).ok_or_else(unsupported)?;
            let second = across(second, along).ok_or_else(unsupported)?;
            let vector = |[x, y, z]: [f64; 3]| Vec3::new(x, y, z).map_err(|_| unsupported());
            let (t, b, leg) = (vector(along)?, vector(first)?, vector(second)?);
            let n = t.cross(b).map_err(|_| unsupported())?;
            let frame = Frame3::try_new(b, n, t).map_err(|_| unsupported())?;
            let [x, y, z] = from;
            let transform = RigidTransform::from_body_frame(frame, Point3::new(x, y, z))
                .map_err(|_| unsupported())?;
            // The second direction in the frame of the first.
            let part = |axis: Vec3| leg.dot(axis).map_err(|_| unsupported());
            let (over, up) = (part(b)?, part(n)?);
            let mut outer: Vec<Point2> = corners
                .iter()
                .map(|&[u, v]| Point2 {
                    x: u + v * over,
                    y: v * up,
                })
                .collect();
            if up < 0.0 {
                outer.reverse();
            }
            let extrusion = extrude(&outer, &[], path_length(pair)).map_err(|_| unsupported())?;
            let placed = TriMesh::from_blob(extrusion.mesh().blob())
                .map_err(|_| unsupported())?
                .placed(&transform)
                .map_err(|_| unsupported())?;
            volume += extrusion.volume_mm3();
            let offset = u32::try_from(vertices.len()).map_err(|_| unsupported())?;
            vertices.extend(stored_vertices(placed.vertices()).ok_or_else(|| {
                CommandError::new(
                    ErrorCode::UnsupportedGeometry,
                    "path_mm",
                    "a segment of the weld line is too short this far from the model origin",
                )
            })?);
            triangles.extend(
                placed
                    .triangles()
                    .iter()
                    .map(|triangle| triangle.map(|corner| corner + offset)),
            );
        }
    }
    let merged = TriMesh::from_buffers(&vertices, &triangles).map_err(|_| unsupported())?;
    let mesh = SolidMesh::composed(&merged, volume).ok_or_else(unsupported)?;
    Ok(WeldSolid {
        mesh,
        length_mm: runs_length(runs),
        volume_mm3: volume,
        shape_signature: signature(spec, runs)?,
    })
}

/// The world length of all runs together.
pub fn runs_length(runs: &[WeldRun]) -> f64 {
    // An empty `sum` of floats is minus zero, which would be shown as "-0".
    runs.iter()
        .fold(0.0, |total, run| total + path_length(&run.points_mm))
}

/// The signature of the inputs a weld solid's volume was computed from.
fn signature(spec: &WeldSpec, runs: &[WeldRun]) -> Result<ContentDigest, CommandError> {
    validate_weld_runs(runs)?;
    let mut bytes = b"BeamCraft/A15/WeldSolid/v2\0".to_vec();
    bytes.extend_from_slice(spec.weld_type.as_token().as_bytes());
    let mut write = |value: f64| {
        beamcraft_geom::canonical_f64_bytes(value)
            .map(|encoded| bytes.extend_from_slice(&encoded))
            .map_err(|_| {
                CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "path_mm",
                    "a weld value must be finite",
                )
                .with_rule("DV-ATTR-003")
            })
    };
    write(spec.size_mm.unwrap_or(0.0))?;
    if let Some(groove) = spec.groove {
        for value in [
            groove.gap_mm,
            groove.root_face_mm,
            groove.angle_rad,
            groove.radius_mm,
        ] {
            write(value)?;
        }
    }
    for run in runs {
        // The point count keeps two runs apart from one longer run.
        write(run.points_mm.len() as f64)?;
        for value in run
            .points_mm
            .iter()
            .chain(run.legs.iter().flatten())
            .flatten()
        {
            write(*value)?;
        }
        for groove in &run.grooves {
            for value in [groove.depth_mm, groove.root_face_mm, groove.root_start_mm] {
                write(value)?;
            }
        }
    }
    Sha256::digest(&bytes)
        .map_err(|_| CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::command::{WeldGeometry, WeldLine, WeldSide, WeldType};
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
                size_mm: Some(5.0),
                groove: None,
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

    #[test]
    fn a_weld_with_a_line_reads_the_shape_and_placement_of_both_parts() {
        let lined = CreateWeld {
            geometry: Some(WeldGeometry {
                line: WeldLine::Contact,
                symbol: crate::model::command::WeldSymbol {
                    all_around: false,
                    contour: crate::model::command::WeldContour::None,
                },
            }),
            ..command(1, 2)
        };
        let footprint = parts().plan(&lined, id(8)).unwrap().footprint;
        for part in [id(1), id(2)] {
            for group in [Group::ShapeInputs, Group::Placement] {
                assert!(footprint.reads().contains(&entry(part, group)));
            }
        }
        assert_eq!(footprint.writes().len(), 7);
    }

    /// The solid of one upright fillet run along `path`.
    fn fillet(size_mm: f64, path: &[[f64; 3]]) -> Result<WeldSolid, CommandError> {
        let spec = WeldSpec {
            size_mm: Some(size_mm),
            ..command(1, 2).weld
        };
        let legs = path
            .windows(2)
            .map(|pair| {
                let along = tangent(pair[0], pair[1]).unwrap_or([1.0, 0.0, 0.0]);
                let up = if along[2].abs() > 0.999 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 1.0]
                };
                let up = across(up, along).unwrap();
                let aside = [
                    up[1] * along[2] - up[2] * along[1],
                    up[2] * along[0] - up[0] * along[2],
                    up[0] * along[1] - up[1] * along[0],
                ];
                [aside, up]
            })
            .collect();
        solid(
            &spec,
            &[WeldRun {
                points_mm: path.to_vec(),
                legs,
                grooves: Vec::new(),
            }],
        )
    }

    #[test]
    fn a_fillet_solid_volume_is_half_the_size_squared_times_the_length() {
        // One straight segment: the prism area is size^2/2, so V = s^2/2 * L exactly.
        let straight = fillet(6.0, &[[0.0; 3], [100.0, 0.0, 0.0]]).unwrap();
        assert_eq!(straight.length_mm(), 100.0);
        assert_eq!(straight.volume_mm3(), 0.5 * 36.0 * 100.0);
        assert!(straight.mesh().vertices().len() >= 6);
        // The same size along a rotated, placed segment keeps the analytic area-length volume
        // (compared within a relative 1e-12: the length is irrational here).
        let lifted = fillet(6.0, &[[10.0, 20.0, 30.0], [40.0, 75.0, 110.0]]).unwrap();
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
        let bent = fillet(8.0, &path).unwrap();
        assert_eq!(bent.length_mm(), 175.0);
        assert_eq!(bent.volume_mm3(), 0.5 * 64.0 * 175.0);
        // One 3-vertex cross-section ring per path point.
        assert_eq!(bent.mesh().vertices().len(), 18);
    }

    #[test]
    fn a_degenerate_or_nonfinite_segment_is_refused_by_the_kernel_admission() {
        // The command validation refuses these first; the builder still fails closed.
        assert_eq!(
            fillet(6.0, &[[0.0; 3], [0.0; 3]]).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
        assert_eq!(
            fillet(6.0, &[[0.0; 3], [f64::NAN, 0.0, 0.0]])
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedGeometry
        );
        assert!(fillet(6.0, &[[0.0; 3], [0.0, 10.0, 0.0]]).is_ok());
    }

    #[test]
    fn the_solid_signature_binds_the_size_and_the_whole_path() {
        let base = fillet(6.0, &[[0.0; 3], [100.0, 0.0, 0.0]]).unwrap();
        let same = fillet(6.0, &[[0.0; 3], [100.0, 0.0, 0.0]]).unwrap();
        assert_eq!(base.shape_signature(), same.shape_signature());
        let bigger = fillet(8.0, &[[0.0; 3], [100.0, 0.0, 0.0]]).unwrap();
        let moved = fillet(6.0, &[[1.0, 0.0, 0.0], [101.0, 0.0, 0.0]]).unwrap();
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
        let placed = fillet(8.0, &ring).unwrap();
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

    /// The parts `1`, `2` and `6` in the assembly `3`, whose main part is `1`.
    fn three_welded_parts() -> Parts {
        let mut parts = assembled_parts();
        parts.set_parent(id(6), id(3));
        parts
    }

    #[test]
    fn the_last_weld_of_a_part_takes_it_out_of_the_assembly() {
        let parts = three_welded_parts();
        let gone = parts
            .unweld(id(1), id(2), &[(id(1), id(6))], id(8))
            .unwrap()
            .unwrap();
        assert_eq!((gone.assembly, &gone.leaving), (id(3), &vec![id(2)]));
        assert_eq!((gone.regroup, gone.dissolved), (None, None));
        assert!(
            gone.footprint
                .writes()
                .contains(&entry(id(2), Group::Relationship))
        );
        // Another weld still joins the two parts, directly or through a third one.
        for others in [vec![(id(2), id(1))], vec![(id(1), id(6)), (id(6), id(2))]] {
            assert_eq!(parts.unweld(id(1), id(2), &others, id(8)).unwrap(), None);
        }
        // Parts of no common assembly keep their membership.
        assert_eq!(
            assembled_parts().unweld(id(1), id(6), &[], id(8)).unwrap(),
            None
        );
    }

    #[test]
    fn an_assembly_with_one_part_left_is_dissolved() {
        let gone = assembled_parts()
            .unweld(id(1), id(2), &[], id(8))
            .unwrap()
            .unwrap();
        assert_eq!(gone.leaving, [id(2)]);
        assert_eq!(gone.dissolved, Some(vec![id(1)]));
        // A nested assembly stays for its parent.
        let mut nested = assembled_parts();
        nested.set_parent(id(3), id(7));
        let gone = nested.unweld(id(1), id(2), &[], id(8)).unwrap().unwrap();
        assert_eq!((gone.leaving, gone.dissolved), (vec![id(2)], None));
    }

    #[test]
    fn the_side_without_the_main_part_leaves_and_stays_together() {
        // 2 is welded to 6; the weld of 2 and the main part 1 goes, named either way round.
        for (main, secondary) in [(1, 2), (2, 1)] {
            let gone = three_welded_parts()
                .unweld(id(main), id(secondary), &[(id(2), id(6))], id(8))
                .unwrap()
                .unwrap();
            assert_eq!(gone.leaving, [id(2), id(6)]);
            assert_eq!(
                gone.regroup,
                Some((
                    AssemblyWork::Create {
                        assembly_id: id(8),
                        name: "P2".into()
                    },
                    id(2)
                ))
            );
            assert_eq!(gone.dissolved, Some(vec![id(1)]));
        }
        assert_eq!(
            three_welded_parts()
                .unweld(id(1), id(2), &[(id(2), id(6))], id(7))
                .unwrap_err()
                .code,
            ErrorCode::DuplicateId
        );
    }
}
