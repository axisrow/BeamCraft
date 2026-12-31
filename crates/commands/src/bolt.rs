// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A05 adapter: `CreateBolt`, committed as the next revision, plus a read of the bolt groups of
//! the head.
//!
//! A bolt group is an element of kind `connection` with its own UUIDv7, label and identity
//! placement, explicitly authored bolt properties (diameter, count, pitch, world origin, unit
//! world direction) and one `bim:connects` record naming the main part, then the part bolted to
//! it. Like an A06 weld it has no material and no derived body; unlike a weld it carries a world
//! placement of its bolts, and the engine refuses a group whose bolts do not lie on both parts
//! (conservative bounds, see the A05 design note). The record lives with the group, so the parts
//! are only read. The engine ([`steel::engine::bolt`]) decides the identity, the parts' kinds
//! and the reachability from the head model; the layer engine re-checks the structural rules on
//! the candidate and the strict verifier checks the committed bytes.
//!
//! Replay of an `op_id` is decided from the revision the host ledger recorded for it: the
//! operation is a replay only when that revision created exactly this group (present there,
//! absent from the revision before), whatever the head holds now. No command renames, edits or
//! moves a group yet; its element placement is the identity. Deleting a bolted part is
//! `DEPENDENCY_CONFLICT` while the group connects it (no cascade); deleting the group is
//! `delete-element`. Copying a group is refused (`DV-REL-011`). A stored `connection` with weld
//! properties is never decoded as a bolt group and vice versa.

use crate::assembly::read_prims;
use crate::definition::{material_lookup, profile_lookup};
use crate::plate::{
    check_footprint, decode, evaluate_decoded, number, part_mesh_change, prior_op_with, property,
    published_mesh, replay_summary, text,
};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::footprint::Footprint;
use beamcraft_engine::solid::rotate_vector;
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionError, RevisionStore};
use beamcraft_layer_engine::authored::{
    Change, Element, Placement as LayerPlacement, Prepare, Resource, schema_identity,
    validate_layers,
};
use beamcraft_layer_engine::{Control, OpenRequest, Reader, Value};
use beamcraft_model::command::CommandError;
use beamcraft_model::command::Placement;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, WorkspaceId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use session::pipeline::{
    RevisionSummary, base_of, control, digest_of, host_uuid, integrity, load_base, open_base,
    summarize,
};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use steel::engine::bolt::Bounds;
use steel::engine::bolt::Faces;
use steel::engine::bolt::GeneratedMemberHole;
use steel::engine::bolt::MemberHoleInput;
use steel::engine::committed::MemberRecord;
use steel::engine::committed::PlateRecord;
use steel::engine::member::{evaluate_member, member_quantities};
use steel::engine::part::PartRecord;
use steel::engine::transaction::PriorOp;
use steel::engine::weld::{PartKind, Parts};
use steel::layer as steel_layer;
use steel::layer::{Bolt as LayerBolt, BoltGroup as LayerBoltGroup};
use steel::model::command::{
    BoltGroupInputs, BoltLength, BoltSpacing, BoltSpec, CreateBolt, CreateBoltGroup, GroupFastener,
    HoleKind, HoleRecord, MAX_HOLES, MemberHoleRecord, UpdateBoltGroup,
};
use steel::model::fastener::{HoleMode, HoleType, SlotAxis};

mod input;
pub use input::{
    GroupInput, PinnedFastener, fastener_by_digest, normalize_group_plane, pinned_fastener,
};

/// Identities of one A05 call beyond the command itself.
pub type BoltContext = crate::CommandContext;

/// One bolt group of the head.
#[derive(Debug, Clone, PartialEq)]
pub struct BoltView {
    /// Identity.
    pub id: ElementId,
    /// Label.
    pub name: String,
    /// The main part.
    pub main: ElementId,
    /// The part bolted to it.
    pub secondary: ElementId,
    /// The authored properties.
    pub spec: BoltSpec,
}

/// Result of `create_bolt`.
#[derive(Debug, Clone, PartialEq)]
pub struct BoltChange {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
    /// The bolt groups of the resulting head.
    pub bolts: Vec<BoltView>,
}

/// The kinds of a pinned model's elements, its bolt groups of both forms, the pinned
/// definitions and the geometry its parts offer the placement and hole decisions.
struct Model {
    parts: Parts,
    bolts: Vec<BoltView>,
    groups: Vec<BoltGroupView>,
    definitions: BTreeMap<ContentDigest, crate::definition::DefinitionRecord>,
    bounds: BTreeMap<ElementId, Bounds>,
    /// The world triangles of every part's stored scene mesh: the face-exact grip geometry
    /// (issue 519 defect B). A part without a usable mesh has no entry and grips per its box.
    faces: BTreeMap<ElementId, Faces>,
    /// The element-local box of every plate (contour extents and the material band of its
    /// `thickness_side`): the frame a generated hole is decided in (A14.4, issue 555).
    slabs: BTreeMap<ElementId, Bounds>,
    /// The plates that carry bend records (A10): their material is folded out of the plane
    /// the slab and the generated-hole decision read, so a group that generates holes does
    /// not drill them.
    folded: std::collections::BTreeSet<ElementId>,
    /// The world placement of every part: the frame a generated hole's polygon is mapped into
    /// (A14.4); any rotation is carried into the plate-local frame (issue 555).
    placements: BTreeMap<ElementId, Placement>,
    /// Identities of the decoded beams and columns: the plate hole decision skips them, the
    /// member decision decides them.
    members: std::collections::BTreeSet<ElementId>,
    /// The member-side facts the generated member-hole decision reads (the F06 member-hole
    /// amendment): world faces, world frame and origin, the replay's element frame and the
    /// straight-member flag, built once per decoded member.
    member_inputs: BTreeMap<ElementId, MemberHoleInput>,
}

fn bolt_of(
    prim: &beamcraft_layer_engine::Prim,
    id: ElementId,
    by_path: &BTreeMap<&str, ElementId>,
) -> Result<BoltView, Refusal> {
    let damaged = || integrity("bolt record is not readable");
    let number_of = |name| property(prim, name).and_then(number).ok_or_else(damaged);
    let vec3 = |name: &str| -> Result<[f64; 3], Refusal> {
        match property(prim, name) {
            Some(Value::Array(items)) => match items.as_slice() {
                [Value::Number(x), Value::Number(y), Value::Number(z)] => Ok([*x, *y, *z]),
                _ => Err(damaged()),
            },
            _ => Err(damaged()),
        }
    };
    let count = match property(prim, "steel:bolt:count") {
        Some(Value::Int(n)) if (1..=512).contains(n) => *n as usize,
        _ => return Err(damaged()),
    };
    let spec = BoltSpec {
        diameter_mm: number_of("steel:bolt:diameterMm")?,
        count,
        pitch_mm: number_of("steel:bolt:pitchMm")?,
        origin_mm: vec3("steel:bolt:originMm")?,
        direction_mm: vec3("steel:bolt:directionMm")?,
    };
    let targets = prim
        .relationships
        .iter()
        .find(|r| r.name == "bim:connects")
        .map(|r| r.targets.as_slice())
        .unwrap_or_default();
    let [main, secondary] = targets else {
        return Err(damaged());
    };
    let part = |path: &String| by_path.get(path.as_str()).copied().ok_or_else(damaged);
    Ok(BoltView {
        id,
        name: property(prim, "bim:name")
            .and_then(text)
            .ok_or_else(damaged)?
            .to_owned(),
        main: part(main)?,
        secondary: part(secondary)?,
        spec,
    })
}

/// The stored record of an A14.3 bolt group (bolt amendment section 4), decoded from the
/// authored properties. The engine's decisions (crossing, grip, length) are already in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupSpec {
    /// Content digest of the pinned fastener definition; `None` for a hole group.
    #[serde(with = "crate::digest_wire::option")]
    pub fastener: Option<ContentDigest>,
    /// World start of the row in millimetres.
    pub point1_mm: [f64; 3],
    /// World end of the row.
    pub point2_mm: [f64; 3],
    /// Unit normal of the reference plane.
    pub plane_normal_mm: [f64; 3],
    /// Rotation about the row in radians.
    pub rotation_rad: f64,
    /// Offset of the whole group along the plane axis in millimetres.
    pub on_plane_mm: f64,
    /// Offset of the whole group along the shank axis in millimetres.
    pub depth_mm: f64,
    /// Distance from `point1` to the first fastener in millimetres.
    pub offset_start_mm: f64,
    /// `spacings`, `pitch` or `offset_end`.
    pub spacing_mode: String,
    /// The value of a generator; `0.0` for an explicit list.
    pub spacing_value_mm: f64,
    /// The authoritative distances between neighbouring fasteners.
    pub spacings_mm: Vec<f64>,
    /// The distances between neighbouring rows across the row line; empty is one row.
    #[serde(default)]
    pub row_spacings_mm: Vec<f64>,
    /// `auto` or `fixed`.
    pub length_mode: String,
    /// The resolved shank length in millimetres.
    pub length_mm: f64,
    /// Whether a washer sits under the head.
    pub washer_under_head: bool,
    /// Whether a washer sits under the nut.
    pub washer_under_nut: bool,
    /// `generate`, `none` or `only` (bolt amendment section 5); `only` is a hole group.
    pub hole_mode: String,
    /// The group's own hole clearance; present exactly when `hole_mode` is `generate`.
    pub hole_clearance_mm: Option<f64>,
    /// The hole diameter of a hole group; present exactly when `hole_mode` is `only`.
    #[serde(default)]
    pub hole_diameter_mm: Option<f64>,
    /// Maximum reach along the axis from the seated bearing plane. Absent means automatic.
    #[serde(default)]
    pub cut_depth_mm: Option<f64>,
    /// `round` or `slotted`.
    #[serde(default = "round_token")]
    pub hole_type: String,
    /// The overall length of a slotted hole.
    #[serde(default)]
    pub slot_length_mm: Option<f64>,
    /// `x` (along the row) or `y` (across it) for a slotted hole.
    #[serde(default)]
    pub slot_axis: Option<String>,
}

fn round_token() -> String {
    "round".to_owned()
}

impl GroupSpec {
    /// The stored hole shape; a damaged slot record reads as a round hole, which the layer's
    /// own validation never admits.
    pub fn hole_type(&self) -> HoleType {
        match (
            self.hole_type.as_str(),
            self.slot_length_mm,
            self.slot_axis.as_deref().and_then(SlotAxis::from_token),
        ) {
            ("slotted", Some(length_mm), Some(axis)) => HoleType::Slotted { length_mm, axis },
            _ => HoleType::Round,
        }
    }

    /// The complete inputs of the stored group over `parts`, with the pinned definition
    /// resolved from `definitions`: what an edit that changes nothing else re-places.
    pub fn stored_inputs(
        &self,
        parts: Vec<ElementId>,
        definitions: &BTreeMap<ContentDigest, crate::definition::DefinitionRecord>,
    ) -> Result<BoltGroupInputs, Refusal> {
        let fastener = match self.fastener {
            None => None,
            Some(digest) => match definitions.get(&digest) {
                Some(crate::definition::DefinitionRecord::Fastener { spec }) => {
                    Some(GroupFastener {
                        digest,
                        spec: spec.clone(),
                    })
                }
                _ => {
                    return Err(integrity(
                        "a committed bolt group's fastener definition is missing",
                    ));
                }
            },
        };
        Ok(BoltGroupInputs {
            parts,
            fastener,
            point1_mm: self.point1_mm,
            point2_mm: self.point2_mm,
            plane_normal_mm: self.plane_normal_mm,
            rotation_rad: self.rotation_rad,
            on_plane_mm: self.on_plane_mm,
            depth_mm: self.depth_mm,
            offset_start_mm: self.offset_start_mm,
            spacing: self.spacing(),
            row_spacings_mm: self.row_spacings_mm.clone(),
            washer_under_head: Some(self.washer_under_head),
            washer_under_nut: Some(self.washer_under_nut),
            length: if self.length_mode == "fixed" {
                BoltLength::Fixed(self.length_mm)
            } else {
                BoltLength::Auto
            },
            hole_mode: HoleMode::from_token(&self.hole_mode),
            hole_clearance_mm: self.hole_clearance_mm,
            cut_depth_mm: self.cut_depth_mm,
            hole_diameter_mm: self.hole_diameter_mm,
            hole_type: self.hole_type(),
        })
    }

    /// The stored generator or explicit list of distances.
    pub fn spacing(&self) -> BoltSpacing {
        match self.spacing_mode.as_str() {
            "pitch" => BoltSpacing::Pitch {
                count: self.spacings_mm.len() + 1,
                pitch_mm: self.spacing_value_mm,
            },
            "offset_end" => BoltSpacing::OffsetEnd {
                count: self.spacings_mm.len() + 1,
                offset_end_mm: self.spacing_value_mm,
            },
            _ => BoltSpacing::Spacings(self.spacings_mm.clone()),
        }
    }

    /// Re-derives the committed fastener positions from the stored group, for display and queries.
    pub fn placed(&self) -> Result<steel::engine::bolt::BoltGroupPlaced, CommandError> {
        use steel::engine::bolt::{BoltGroupPlaced, StoredPlacement};
        BoltGroupPlaced::from_stored(&StoredPlacement {
            point1_mm: self.point1_mm,
            point2_mm: self.point2_mm,
            plane_normal_mm: self.plane_normal_mm,
            rotation_rad: self.rotation_rad,
            on_plane_mm: self.on_plane_mm,
            depth_mm: self.depth_mm,
            offset_start_mm: self.offset_start_mm,
            spacings_mm: self.spacings_mm.clone(),
            row_spacings_mm: self.row_spacings_mm.clone(),
            length_mm: self.length_mm,
            washer_under_head: self.washer_under_head,
            washer_under_nut: self.washer_under_nut,
        })
    }
}

/// A committed bolt group whose bolts are too short for the pack they clamp now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShortBolts {
    /// The bolt group.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Its label.
    pub name: String,
    /// The length the bolts have, in millimetres.
    pub length_mm: f64,
    /// The length the head, the washers, the pack, the nut and the thread past it need.
    pub required_mm: f64,
}

/// One A14.3 bolt group of the head.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoltGroupView {
    /// Resolved from the model for property editing, even when the library has changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<PinnedFastener>,
    /// Identity.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Label.
    pub name: String,
    /// Connected parts, main part first.
    #[serde(with = "crate::view::identity::list")]
    pub parts: Vec<ElementId>,
    /// The stored record.
    pub spec: GroupSpec,
}

pub(crate) fn bolt_group_of(
    prim: &beamcraft_layer_engine::Prim,
    id: ElementId,
    by_path: &BTreeMap<&str, ElementId>,
) -> Result<BoltGroupView, Refusal> {
    let damaged = || integrity("bolt group record is not readable");
    let number_of = |name| property(prim, name).and_then(number).ok_or_else(damaged);
    let vec3 = |name: &str| -> Result<[f64; 3], Refusal> {
        match property(prim, name) {
            Some(Value::Array(items)) => match items.as_slice() {
                [Value::Number(x), Value::Number(y), Value::Number(z)] => Ok([*x, *y, *z]),
                _ => Err(damaged()),
            },
            _ => Err(damaged()),
        }
    };
    let flag = |name: &str| match property(prim, name) {
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(damaged()),
    };
    let token = |name: &str| -> Result<String, Refusal> {
        property(prim, name)
            .and_then(text)
            .map(str::to_owned)
            .ok_or_else(damaged)
    };
    let fastener = match property(prim, "steel:bolt:fastener") {
        Some(value) => Some(
            text(value)
                .and_then(|t| t.parse::<ContentDigest>().ok())
                .ok_or_else(damaged)?,
        ),
        None => None,
    };
    let optional_number = |name: &str| -> Result<Option<f64>, Refusal> {
        match property(prim, name) {
            Some(Value::Number(value)) => Ok(Some(*value)),
            Some(_) => Err(damaged()),
            None => Ok(None),
        }
    };
    let spacings = match property(prim, "steel:bolt:spacingsMm") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| number(v).ok_or_else(damaged))
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(damaged()),
    };
    let targets = prim
        .relationships
        .iter()
        .find(|r| r.name == "bim:connects")
        .map(|r| r.targets.as_slice())
        .unwrap_or_default();
    let part = |path: &String| by_path.get(path.as_str()).copied().ok_or_else(damaged);
    let parts = targets.iter().map(part).collect::<Result<Vec<_>, _>>()?;
    Ok(BoltGroupView {
        pinned: None,
        id,
        name: property(prim, "bim:name")
            .and_then(text)
            .ok_or_else(damaged)?
            .to_owned(),
        parts,
        spec: GroupSpec {
            fastener,
            point1_mm: vec3("steel:bolt:point1Mm")?,
            point2_mm: vec3("steel:bolt:point2Mm")?,
            plane_normal_mm: vec3("steel:bolt:planeNormalMm")?,
            rotation_rad: number_of("steel:bolt:rotationRad")?,
            on_plane_mm: number_of("steel:bolt:onPlaneMm")?,
            depth_mm: number_of("steel:bolt:depthMm")?,
            offset_start_mm: number_of("steel:bolt:offsetStartMm")?,
            spacing_mode: token("steel:bolt:spacingMode")?,
            spacing_value_mm: number_of("steel:bolt:spacingValueMm")?,
            spacings_mm: spacings,
            row_spacings_mm: match property(prim, "steel:bolt:rowSpacingsMm") {
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|v| number(v).ok_or_else(damaged))
                    .collect::<Result<Vec<_>, _>>()?,
                Some(_) => return Err(damaged()),
                None => Vec::new(),
            },
            length_mode: token("steel:bolt:lengthMode")?,
            length_mm: number_of("steel:bolt:lengthMm")?,
            washer_under_head: flag("steel:bolt:washerUnderHead")?,
            washer_under_nut: flag("steel:bolt:washerUnderNut")?,
            hole_mode: token("steel:bolt:holeMode")?,
            hole_clearance_mm: optional_number("steel:bolt:holeClearanceMm")?,
            cut_depth_mm: optional_number("steel:bolt:cutDepthMm")?,
            hole_diameter_mm: optional_number("steel:bolt:holeDiameterMm")?,
            hole_type: token("steel:bolt:holeType")?,
            slot_length_mm: optional_number("steel:bolt:slotLengthMm")?,
            slot_axis: match property(prim, "steel:bolt:slotAxis") {
                Some(_) => Some(token("steel:bolt:slotAxis")?),
                None => None,
            },
        },
    })
}

/// The geometry the placement and hole decisions read: conservative world bounds of every
/// decoded part, the world triangles of its stored scene mesh (the face-exact grip geometry,
/// issue 519 defect B), its world placement, the member identities and every plate's local box,
/// and the member-side facts the member hole decision reads.
#[derive(Default)]
pub(crate) struct Geometry {
    /// Conservative world bounds of every part.
    pub(crate) bounds: BTreeMap<ElementId, Bounds>,
    /// The world triangles of every part's stored scene mesh: a part without a usable mesh
    /// has no entry and grips per its box.
    pub(crate) faces: BTreeMap<ElementId, Faces>,
    /// The world placement of every part.
    pub(crate) placements: BTreeMap<ElementId, Placement>,
    /// The decoded beams and columns.
    pub(crate) members: std::collections::BTreeSet<ElementId>,
    /// The element-local box of every plate.
    pub(crate) slabs: BTreeMap<ElementId, Bounds>,
    /// The plates that carry bend records (A10).
    pub(crate) folded: std::collections::BTreeSet<ElementId>,
    /// The member-side facts the generated member-hole decision reads.
    pub(crate) member_inputs: BTreeMap<ElementId, MemberHoleInput>,
}

impl Geometry {
    /// The same facts for plates an import stages in the same revision, in document order: what
    /// a group placed after them reads. A staged plate keeps the mesh it was staged with, so a
    /// later group measures it before the holes it gained, as it measures a member.
    pub(crate) fn extend(
        &mut self,
        plates: &[(
            steel::engine::command::AuthoredPlate,
            Option<crate::plate::DerivedMesh>,
        )],
    ) -> Result<(), Refusal> {
        for (authored, mesh) in plates {
            stage_plate(self, authored, mesh, Framed::Refuse)?;
        }
        Ok(())
    }
}

/// The world facts one plate offers the placement and hole decisions: its conservative world
/// bounds, the world triangles of its stored scene mesh when it has a usable one, its
/// placement and its element-local box. `None` for a framed (out-of-plane contour) plate under
/// `Framed::Skip`; `Framed::Refuse` refuses it.
struct PlateGeometry {
    /// Conservative world bounds.
    bounds: Bounds,
    /// The world triangles of the stored scene mesh, when the plate has a usable one.
    faces: Option<Faces>,
    /// The placement.
    placement: Placement,
    /// The element-local box.
    slab: Bounds,
}

fn plate_geometry(
    authored: &steel::engine::command::AuthoredPlate,
    mesh: &Option<crate::plate::DerivedMesh>,
    framed: Framed,
) -> Result<Option<PlateGeometry>, Refusal> {
    // A framed (out-of-plane contour) plate carries its material along its contour frame, not
    // the element-local Z this slab and the world bounds assume, so the bearing and
    // generated-hole decisions would read the wrong slab and mis-decide (the review on the 1111
    // batch). Refuse the group honestly; the frame-aware bolt slice is a documented follow-up.
    if authored.contour_points_mm.iter().any(|p| p[2] != 0.0) {
        if framed == Framed::Skip {
            return Ok(None);
        }
        return Err(Refusal::new(
            ErrorCode::UnsupportedGeometry,
            "a framed (out-of-plane contour) plate in a bolt group has no slab this \
             slice reads",
        ));
    }
    let placement = authored.placement;
    let translation = placement.translation_mm;
    // The local box lays the thickness off by the authored side (issue 555 finding 3):
    // one shared definition, never `+ thickness` upwards by assumption.
    let Some([min, max]) = authored.local_box_mm() else {
        return Err(integrity("a committed plate has no contour points"));
    };
    // The placement turns the local box: its world bounds contain every turned corner.
    let mut world_min = [f64::INFINITY; 3];
    let mut world_max = [f64::NEG_INFINITY; 3];
    for corner_z in [min[2], max[2]] {
        for corner_y in [min[1], max[1]] {
            for corner_x in [min[0], max[0]] {
                let turned =
                    rotate_vector([corner_x, corner_y, corner_z], placement.orientation_xyzw);
                world_min[0] = world_min[0].min(turned[0] + translation[0]);
                world_min[1] = world_min[1].min(turned[1] + translation[1]);
                world_min[2] = world_min[2].min(turned[2] + translation[2]);
                world_max[0] = world_max[0].max(turned[0] + translation[0]);
                world_max[1] = world_max[1].max(turned[1] + translation[1]);
                world_max[2] = world_max[2].max(turned[2] + translation[2]);
            }
        }
    }
    Ok(Some(PlateGeometry {
        bounds: [world_min, world_max],
        faces: part_faces(mesh, &placement),
        placement,
        slab: [min, max],
    }))
}

/// Adds the facts of one plate to the geometry.
fn stage_plate(
    geometry: &mut Geometry,
    authored: &steel::engine::command::AuthoredPlate,
    mesh: &Option<crate::plate::DerivedMesh>,
    framed: Framed,
) -> Result<(), Refusal> {
    let Some(plate) = plate_geometry(authored, mesh, framed)? else {
        return Ok(());
    };
    geometry.slabs.insert(authored.id, plate.slab);
    if !authored.bends.is_empty() {
        geometry.folded.insert(authored.id);
    }
    geometry.bounds.insert(authored.id, plate.bounds);
    if let Some(faces) = plate.faces {
        geometry.faces.insert(authored.id, faces);
    }
    geometry.placements.insert(authored.id, plate.placement);
    Ok(())
}

/// The world-space triangles of a part's stored scene mesh, turned by its placement. A mesh
/// that is not a usable triangle list is no faces at all: the part then grips per its
/// conservative box, which errs long and never under.
fn part_faces(mesh: &Option<crate::plate::DerivedMesh>, placement: &Placement) -> Option<Faces> {
    let published = published_mesh(mesh.as_ref()?)?;
    let [tx, ty, tz] = placement.translation_mm;
    let world = |v: [f32; 3]| {
        let turned = rotate_vector(
            [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])],
            placement.orientation_xyzw,
        );
        [turned[0] + tx, turned[1] + ty, turned[2] + tz]
    };
    let mut faces = Vec::with_capacity(published.triangles.len());
    for triangle in &published.triangles {
        let point = |i: u32| published.points.get(i as usize).copied();
        let (a, b, c) = (
            point(triangle[0])?,
            point(triangle[1])?,
            point(triangle[2])?,
        );
        faces.push([world(a), world(b), world(c)]);
    }
    Some(faces)
}

/// Conservative world bounds of every decoded part: a plate contributes the exact box of its
/// contour extruded by its thickness on its authored side, turned by its placement; a member its two world axis
/// points expanded by half the section's bounding-box diagonal in every axis (which contains it
/// under any roll and any placement rotation). Alongside the bounds it collects every part's
/// world faces (issue 519 defect B), placement and the member identities the hole decision
/// (A14.4) needs.
/// Builds the scene element and the proxy mesh of every committed bolt group of a decoded head
/// (issue 512, issue 558), with each fastener's nut stack seated on the far face of the joint it
/// clamps (issue 562 item 5). The joint is measured on the same world geometry the placement
/// reads; a read never refuses for it: a model whose geometry this slice cannot measure (a
/// framed plate) draws the prototype's tip-hung stack instead.
pub(crate) fn attach_bolt_scene(
    decoded: &mut crate::plate::Decoded,
    views: Vec<BoltGroupView>,
) -> Result<(), Refusal> {
    if views.is_empty() {
        return Ok(());
    }
    let geometry = world_geometry_for(decoded, Framed::Skip).ok();
    let mut scene = Vec::new();
    let mut short = Vec::new();
    for view in views {
        // A hole group cuts group-owned holes in its parts and places no 3D fastener hardware
        // or proxy mesh.
        let Some(digest) = view.spec.fastener else {
            continue;
        };
        let spec = match decoded.definitions.get(&digest) {
            Some(crate::definition::DefinitionRecord::Fastener { spec }) => spec.clone(),
            _ => {
                return Err(integrity(
                    "a committed bolt group's fastener definition is missing",
                ));
            }
        };
        let clearance = view
            .spec
            .hole_clearance_mm
            .unwrap_or(spec.hole_clearance_mm);
        let mut placed = view.spec.placed()?;
        let missing = geometry.as_ref().and_then(|geometry| {
            steel::engine::bolt::missing_length_mm(
                &placed,
                &spec,
                clearance,
                &view.parts,
                &geometry.bounds,
                &geometry.faces,
                &geometry.member_inputs,
                view.spec.cut_depth_mm,
            )
        });
        if let Some(required_mm) = missing {
            short.push(ShortBolts {
                id: view.id,
                name: view.name.clone(),
                length_mm: placed.length_mm,
                required_mm,
            });
        }
        let far = geometry
            .as_ref()
            .map(|geometry| {
                steel::engine::bolt::far_faces_with_members(
                    &mut placed,
                    &spec,
                    clearance,
                    &view.parts,
                    &geometry.bounds,
                    &geometry.faces,
                    &geometry.member_inputs,
                    view.spec.cut_depth_mm,
                )
            })
            .unwrap_or_default();
        let (element, solid) =
            steel::engine::bolt_scene::scene_element(view.id, &placed, &spec, &far)
                .map_err(Refusal::from)?;
        // The merged fastener mesh a view draws is also the group's proxy representation
        // (issue 558): an export reads the proxy mesh, so without it the file carries an
        // empty element and the bolts and washers are gone from the picture.
        if let Some(meta) = decoded.elements.get_mut(&view.id) {
            meta.mesh = crate::plate::published_mesh(&crate::plate::kernel_mesh(&solid)?);
        }
        scene.push(element);
    }
    decoded.connection_scene.extend(scene);
    decoded.short_bolts = short;
    Ok(())
}

/// What the world geometry does with a framed (out-of-plane contour) plate.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Framed {
    /// Refuse: a group placement must not read a slab this slice cannot model.
    Refuse,
    /// Leave the plate out: a drawing query measures what it can and falls back otherwise.
    Skip,
}

/// The world geometry of one head, for an import that then extends it with the plates it
/// stages in the same revision ([`Geometry::extend`]).
pub(crate) fn world_geometry(decoded: &crate::plate::Decoded) -> Result<Geometry, Refusal> {
    world_geometry_for(decoded, Framed::Refuse)
}

fn world_geometry_for(
    decoded: &crate::plate::Decoded,
    framed: Framed,
) -> Result<Geometry, Refusal> {
    let mut geometry = Geometry::default();
    let profiles = profile_lookup(&decoded.definitions);
    for (authored, mesh) in &decoded.plates {
        stage_plate(&mut geometry, authored, mesh, framed)?;
    }
    for (authored, mesh) in &decoded.members {
        let Geometry {
            bounds,
            faces,
            placements,
            members,
            member_inputs,
            ..
        } = &mut geometry;
        let placement = authored.placement;
        let translation = placement.translation_mm;
        members.insert(authored.id);
        let (width, height) = profiles(&authored.profile)?.extent_mm();
        // Half the diagonal of the section's bounding box contains every rolled cross-section.
        // The box spans the whole path (one chord for a straight member, the polyline for a
        // polybeam) plus that reach, which any placement rotation keeps exact.
        let reach = 0.5 * (width * width + height * height).sqrt();
        let Some(first) = authored.axis_points_mm.first() else {
            return Err(integrity("a committed member has no path points"));
        };
        let world = |[x, y, z]: [f64; 3]| {
            let turned = rotate_vector([x, y, z], placement.orientation_xyzw);
            [
                turned[0] + translation[0],
                turned[1] + translation[1],
                turned[2] + translation[2],
            ]
        };
        let mut corner = world(*first);
        let mut opposite = corner;
        for p in &authored.axis_points_mm {
            let w = world(*p);
            corner[0] = corner[0].min(w[0]);
            corner[1] = corner[1].min(w[1]);
            corner[2] = corner[2].min(w[2]);
            opposite[0] = opposite[0].max(w[0]);
            opposite[1] = opposite[1].max(w[1]);
            opposite[2] = opposite[2].max(w[2]);
        }
        let expand =
            |[x, y, z]: [f64; 3], sign: f64| [x + sign * reach, y + sign * reach, z + sign * reach];
        let min = expand(corner, -1.0);
        let max = expand(opposite, 1.0);
        bounds.insert(authored.id, [min, max]);
        // Measure the stack before bolt drilling. Otherwise a ray down an existing
        // bore sees the opposite flange on redraw or edit. Retain independent cuts
        // and holes. The final replay still checks collisions with other groups.
        let restored;
        let mesh = if authored
            .hole_records
            .iter()
            .any(|hole| hole.owner.is_some())
        {
            let mut stock = authored.clone();
            stock.hole_records.retain(|hole| hole.owner.is_none());
            let body = evaluate_member(&stock, profiles(&stock.profile)?)?;
            restored = Some(crate::plate::kernel_mesh(&body.solid)?);
            &restored
        } else {
            mesh
        };
        if let Some(part_faces) = part_faces(mesh, &placement) {
            faces.insert(authored.id, part_faces);
        }
        placements.insert(authored.id, placement);
        member_inputs.insert(
            authored.id,
            steel::engine::member::member_hole_input(
                authored,
                &profiles(&authored.profile)?,
                faces.get(&authored.id).cloned().unwrap_or_default(),
            )?,
        );
    }
    Ok(geometry)
}

/// A group that generates holes does not drill a folded plate (A10): the generated-hole
/// decision reads the developed outline's box in the flat, which is not where the folded
/// material lies. The plate stays a part the group connects; its holes are authored on the
/// developed blank, by `add-hole` or by the directional pass. `folded` holds the bent plates of
/// the model the group is decided against.
pub(crate) fn admit_drilled(
    folded: &std::collections::BTreeSet<ElementId>,
    inputs: &BoltGroupInputs,
) -> Result<(), Refusal> {
    if inputs.resolved_hole_mode() == steel::model::fastener::HoleMode::None {
        return Ok(());
    }
    if inputs.parts.iter().any(|part| folded.contains(part)) {
        return Err(CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "hole_mode",
            "a bolt group does not drill a folded plate; add its holes with add-hole or the \
             directional pass",
        )
        .into());
    }
    Ok(())
}

fn model_of(request: &OpenRequest, control: &Control) -> Result<Model, Refusal> {
    // The structural rules (A05-V01 and A06-V01 among them) run before anything is read, so a
    // damaged record is refused rather than reported or replayed.
    validate_layers(request.clone(), schema_identity()?, control)?;
    let mut reader = Reader::default();
    let opened = reader.open(request.clone(), control)?;
    let prims = read_prims(&reader, &opened.context, control)?;
    let (parts, bolts, groups) = records_of(&prims)?;
    let mut model = Model {
        parts,
        bolts,
        groups,
        definitions: BTreeMap::new(),
        bounds: BTreeMap::new(),
        placements: BTreeMap::new(),
        members: std::collections::BTreeSet::new(),
        faces: BTreeMap::new(),
        slabs: BTreeMap::new(),
        folded: std::collections::BTreeSet::new(),
        member_inputs: BTreeMap::new(),
    };
    let decoded = decode(&reader, &opened, control)?;
    let geometry = world_geometry(&decoded)?;
    model.bounds = geometry.bounds;
    model.slabs = geometry.slabs;
    model.folded = geometry.folded;
    model.faces = geometry.faces;
    model.placements = geometry.placements;
    model.members = geometry.members;
    model.member_inputs = geometry.member_inputs;
    model.definitions = decoded.definitions;
    Ok(model)
}

/// The records of one head before any plate geometry: the kind of every part, the placed A05
/// bolts and the A14.3 groups, from the element records alone. A caller that needs only what
/// a group lists and its hole mode takes none of the world geometry of the plates along, and
/// so none of the ceiling of the bolt slice (a framed plate refuses a group).
pub(crate) fn records_of(
    prims: &[beamcraft_layer_engine::Prim],
) -> Result<(Parts, Vec<BoltView>, Vec<BoltGroupView>), Refusal> {
    let by_path: BTreeMap<&str, ElementId> = prims
        .iter()
        .filter_map(|p| {
            let id = ElementId::parse(p.element_id.as_deref()?).ok()?;
            Some((p.path.as_str(), id))
        })
        .collect();
    let mut parts = Parts::default();
    let mut bolts = Vec::new();
    let mut groups = Vec::new();
    for prim in prims {
        let Some(id) = by_path.get(prim.path.as_str()).copied() else {
            continue;
        };
        // Only owned 0.1.0 parametric elements are interpreted, as the structural validator does;
        // newer, foreign or other-mode content stays inert and is never decoded as a bolt group.
        let supported = !prim.sources.is_empty()
            && prim.sources.iter().all(|s| s.owned)
            && property(prim, "bim:schemaVersion").and_then(text) == Some("0.1.0")
            && property(prim, "bim:geometryMode").and_then(text) == Some("parametric");
        let kind = match property(prim, "bim:elementKind")
            .and_then(text)
            .filter(|_| supported)
        {
            Some("plate" | "beam" | "column") => PartKind::Part,
            Some("assembly") => PartKind::Assembly,
            Some("connection")
                if property(prim, "steel:connection:type").and_then(text) != Some("bolt_group") =>
            {
                PartKind::Other
            }
            // The definition digest discriminates an A14.3 group from an A05 annotation group;
            // the structural validator has already refused a mixed property set.
            Some("connection") if property(prim, "steel:bolt:point1Mm").is_some() => {
                groups.push(bolt_group_of(prim, id, &by_path)?);
                PartKind::Other
            }
            Some("connection") => {
                bolts.push(bolt_of(prim, id, &by_path)?);
                PartKind::Other
            }
            _ => PartKind::Other,
        };
        parts.insert(id, kind);
    }
    bolts.sort_by_key(|b| b.id);
    groups.sort_by_key(|g| g.id);
    Ok((parts, bolts, groups))
}

/// The bolt group `id` as the operation committed at `sequence` created it: present in that
/// revision and absent (as any element) from the revision before it. `None` when that revision
/// did not create such a group, so the operation id belongs to another request.
fn created_by(
    store: &RevisionStore,
    sequence: u64,
    id: &ElementId,
    control: &Control,
) -> Result<Option<BoltView>, Refusal> {
    let at = store.open_at(sequence)?;
    let model = model_of(&open_base(&base_of(&at)?)?, control)?;
    let Some(bolt) = model.bolts.into_iter().find(|b| b.id == *id) else {
        return Ok(None);
    };
    if sequence > 1 {
        let before = store.open_at(sequence - 1)?;
        if model_of(&open_base(&base_of(&before)?)?, control)?
            .parts
            .kind(id)
            .is_some()
        {
            return Ok(None);
        }
    }
    Ok(Some(bolt))
}

/// Whether the pinned model holds a bolt group of this identity, of either form (for
/// `delete-element` and `copy-element`).
pub(crate) fn is_bolt(
    request: &OpenRequest,
    id: &ElementId,
    control: &Control,
) -> Result<bool, Refusal> {
    let model = model_of(request, control)?;
    Ok(model.bolts.iter().any(|b| b.id == *id) || model.groups.iter().any(|g| g.id == *id))
}

/// Whether the host ledger already accepted this operation. A retry of an accepted edit
/// reaches the replay comparison instead of a command-line argument guard, so its content —
/// not its argument shape — decides between `bolt_group_replayed` and `OP_ID_REUSE`.
pub fn op_accepted(store: &RevisionStore, op_id: &OpId) -> Result<bool, Refusal> {
    let op_host = host_uuid(&op_id.to_string())?;
    let (prior, _) = prior_op_with(store, &op_host, || {
        digest_of(b"the accepted request is decided from the operation's revision")
    })?;
    Ok(matches!(prior, PriorOp::Accepted { .. }))
}

/// The bolt listing of one verified head, both collections from a single revision so a paged
/// listing ranges over one snapshot: the bolt groups as their model views and the placed
/// A14.3 groups (empty vectors for a store without a revision).
pub fn bolt_listing(store: &RevisionStore) -> Result<(Vec<BoltView>, Vec<BoltGroupView>), Refusal> {
    let control = control();
    let revision = match store.open() {
        Ok(revision) => revision,
        Err(RevisionError::NoRevision) => return Ok((Vec::new(), Vec::new())),
        Err(error) => return Err(error.into()),
    };
    let content = revision.manifest().content();
    let damaged = |_| integrity("head manifest identity is not a UUIDv7");
    let project = ProjectId::parse(content.project().as_str()).map_err(damaged)?;
    let workspace = WorkspaceId::parse(content.workspace().as_str()).map_err(damaged)?;
    let (_, base) = load_base(store, &project, &workspace)?;
    let model = model_of(&open_base(&base)?, &control)?;
    Ok((model.bolts, model.groups))
}

/// The bolt groups of the verified head (empty for a store without a revision).
pub fn bolts(store: &RevisionStore) -> Result<Vec<BoltView>, Refusal> {
    bolt_listing(store).map(|(bolts, _)| bolts)
}

/// The placed A14.3 bolt groups of the verified head (empty for a store without a revision).
pub fn bolt_groups(store: &RevisionStore) -> Result<Vec<BoltGroupView>, Refusal> {
    bolt_listing(store).map(|(_, groups)| groups)
}

/// The stored record a command with these inputs and placement writes: the placement decision
/// already carries the expanded spacings, the resolved length and the washer switches, and
/// the hole mode and clearance follow the inputs and the definition (A14.4).
fn expected_spec(
    inputs: &BoltGroupInputs,
    placed: &steel::engine::bolt::BoltGroupPlaced,
) -> GroupSpec {
    let (spacing_mode, spacing_value_mm) = match &inputs.spacing {
        BoltSpacing::Spacings(_) => ("spacings".to_owned(), 0.0),
        BoltSpacing::Pitch { pitch_mm, .. } => ("pitch".to_owned(), *pitch_mm),
        BoltSpacing::OffsetEnd { offset_end_mm, .. } => ("offset_end".to_owned(), *offset_end_mm),
    };
    GroupSpec {
        fastener: inputs.fastener.as_ref().map(|fastener| fastener.digest),
        point1_mm: inputs.point1_mm,
        point2_mm: inputs.point2_mm,
        plane_normal_mm: inputs.plane_normal_mm,
        rotation_rad: inputs.rotation_rad,
        on_plane_mm: inputs.on_plane_mm,
        depth_mm: inputs.depth_mm,
        offset_start_mm: inputs.offset_start_mm,
        spacing_mode,
        spacing_value_mm,
        spacings_mm: placed.spacings_mm.clone(),
        row_spacings_mm: inputs.row_spacings_mm.clone(),
        length_mode: match inputs.length {
            BoltLength::Auto => "auto".to_owned(),
            BoltLength::Fixed(_) => "fixed".to_owned(),
        },
        length_mm: placed.length_mm,
        washer_under_head: placed.washer_under_head,
        washer_under_nut: placed.washer_under_nut,
        hole_mode: inputs.resolved_hole_mode().token().to_owned(),
        hole_clearance_mm: match inputs.resolved_hole_mode() {
            HoleMode::Generate => inputs.resolved_hole_clearance_mm(),
            HoleMode::None | HoleMode::Only => None,
        },
        cut_depth_mm: inputs.cut_depth_mm,
        hole_diameter_mm: match inputs.fastener {
            None => inputs.hole_diameter_mm,
            Some(_) => None,
        },
        hole_type: inputs.hole_type.token().to_owned(),
        slot_length_mm: match inputs.hole_type {
            HoleType::Slotted { length_mm, .. } => Some(length_mm),
            HoleType::Round => None,
        },
        slot_axis: match inputs.hole_type {
            HoleType::Slotted { axis, .. } => Some(axis.token().to_owned()),
            HoleType::Round => None,
        },
    }
}

/// Deterministic record identity of generated hole `index` of the operation (A14.4), as
/// [`steel::model::command::derived_op_id`] derives it. A retry of the same operation authors
/// the same record identities, so the committed result never depends on where fresh ids would
/// come from.
fn derived_op_id(op: OpId, index: usize) -> Result<OpId, Refusal> {
    steel::model::command::derived_op_id(op, index)
        .map_err(|_| integrity("the generated hole identity is not a UUIDv7"))
}

/// The changes a group's generated holes add (A14.4 and the F06 member-hole amendment): the
/// complete new record set and the rewritten mesh of every affected plate and member, with the
/// footprint writes the records cost. The records named by `keep`/`keep_member` are kept; an
/// update passes the filters that drop the group's old records, so regeneration and removal
/// share one path. A hole that does not fit (outside the outline or the walls, into another
/// record, past the record or ordinal cap) refuses the whole command and nothing is written.
#[allow(clippy::too_many_arguments)]
fn hole_changes(
    op_id: OpId,
    group: ElementId,
    holes: &[steel::engine::bolt::GeneratedHole],
    member_holes: &[GeneratedMemberHole],
    keep: &dyn Fn(&HoleRecord) -> bool,
    keep_member: &dyn Fn(&MemberHoleRecord) -> bool,
    base_request: &OpenRequest,
    control: &Control,
    footprint: Footprint,
) -> Result<(Vec<Change>, Footprint), Refusal> {
    let owned: Vec<_> = holes.iter().map(|hole| (group, hole)).collect();
    let member_owned: Vec<_> = member_holes.iter().map(|hole| (group, hole)).collect();
    let written = regenerated_holes(
        op_id,
        &owned,
        &member_owned,
        &BTreeSet::from([group]),
        keep,
        keep_member,
        base_request,
        control,
        footprint,
        None,
    )?;
    Ok((written.changes, written.footprint))
}

/// [`hole_changes`] over several groups at once, each new hole tagged with its owning group,
/// so groups sharing a part rewrite its record set once (issue 544). `moved` replaces the
/// head's authored record of that plate (a part the same command moves). The record
/// identities stay a pure function of the operation: the derived ids take one shared serial
/// over the plates first, then the members, each in decision order, so a retry authors the
/// same identities.
#[allow(clippy::too_many_arguments)]
fn regenerated_holes(
    op_id: OpId,
    owned: &[(ElementId, &steel::engine::bolt::GeneratedHole)],
    member_owned: &[(ElementId, &GeneratedMemberHole)],
    regenerating: &BTreeSet<ElementId>,
    keep: &dyn Fn(&HoleRecord) -> bool,
    keep_member: &dyn Fn(&MemberHoleRecord) -> bool,
    base_request: &OpenRequest,
    control: &Control,
    footprint: Footprint,
    moved: Option<&steel::engine::command::AuthoredPlate>,
) -> Result<Followed, Refusal> {
    let mut reader = Reader::default();
    let opened = reader.open(base_request.clone(), control)?;
    let decoded = decode(&reader, &opened, control)?;
    let (plates, members) = evaluate_decoded(&decoded)?;
    let materials = material_lookup(&decoded.definitions);
    let profiles = profile_lookup(&decoded.definitions);
    let mut by_part: BTreeMap<ElementId, Vec<(ElementId, &steel::engine::bolt::GeneratedHole)>> =
        BTreeMap::new();
    for (group, hole) in owned {
        by_part.entry(hole.part).or_default().push((*group, *hole));
    }
    // A group that turns generate off still drops its records: every plate carrying them is
    // rewritten even when no new hole is decided.
    for plate in &plates {
        if plate
            .authored
            .hole_records
            .iter()
            .any(|r| r.owner.is_some_and(|owner| regenerating.contains(&owner)))
        {
            by_part.entry(plate.authored.id).or_default();
        }
    }
    let mut by_member: BTreeMap<ElementId, Vec<(ElementId, &GeneratedMemberHole)>> =
        BTreeMap::new();
    for (group, hole) in member_owned {
        by_member
            .entry(hole.part)
            .or_default()
            .push((*group, *hole));
    }
    for member in &members {
        if member
            .authored
            .hole_records
            .iter()
            .any(|r| r.owner.is_some_and(|owner| regenerating.contains(&owner)))
        {
            by_member.entry(member.authored.id).or_default();
        }
    }
    let mut changes = Vec::new();
    let mut footprint = footprint;
    let mut parts = Vec::new();
    let mut serial = 0usize;
    for (part, part_holes) in by_part {
        let head = plates
            .iter()
            .find(|p| p.authored.id == part)
            .ok_or_else(|| integrity("a generating group named a plate the head does not hold"))?;
        let mut next = match moved {
            Some(plate) if plate.id == part => plate.clone(),
            _ => head.authored.clone(),
        };
        next.hole_records.retain(keep);
        let next_ordinal = decoded
            .hole_history
            .get(&part)
            .map_or(0usize, |h| usize::from(h.next_ordinal));
        for (index, (group, hole)) in part_holes.into_iter().enumerate() {
            let ordinal = next_ordinal + index;
            if next.hole_records.len() >= MAX_HOLES {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    "hole",
                    "more than 64 holes on one plate",
                )
                .with_rule("DV-LIM-001")
                .into());
            }
            if ordinal > 999 {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    "hole.ordinal",
                    "hole ordinal capacity exhausted",
                )
                .into());
            }
            let record_id = derived_op_id(op_id, serial)?;
            serial += 1;
            next.hole_records.push(HoleRecord {
                operation_id: record_id,
                ordinal,
                polygon_mm: hole.polygon_mm.clone(),
                kind: HoleKind::Hole,
                axis_direction_mm: [0.0, 0.0, 1.0],
                owner: Some(group),
            });
        }
        next.hole_records.sort_by_key(|r| r.ordinal);
        // The replay is the refusal gate: a hole that does not fit refuses the command.
        let body = steel::engine::command::evaluate_plate(&next).map_err(generated_hole_refusal)?;
        let quantities =
            body.quantities_for(next.material.as_ref().map(&materials).transpose()?)?;
        let record = PlateRecord {
            authored: next.clone(),
            body: body.clone(),
            quantities,
        };
        changes.push(steel_layer::hole_records(
            part.to_string(),
            next.hole_records.clone(),
        ));
        changes.push(part_mesh_change(&record)?);
        parts.push(PartRecord::Plate(Box::new(record)));
        footprint = footprint.union(Footprint::for_update(
            part, false, false, true, false, None,
        )?)?;
    }
    for (part, part_holes) in by_member {
        let head = members
            .iter()
            .find(|m| m.authored.id == part)
            .ok_or_else(|| integrity("a generating group named a member the head does not hold"))?;
        let mut next = head.authored.clone();
        next.hole_records.retain(keep_member);
        let next_ordinal = decoded
            .member_hole_history
            .get(&part)
            .map_or(0usize, |h| usize::from(h.next_ordinal));
        for (index, (group, hole)) in part_holes.into_iter().enumerate() {
            let ordinal = next_ordinal + index;
            if next.hole_records.len() >= MAX_HOLES {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    "hole",
                    "more than 64 holes on one member",
                )
                .with_rule("DV-LIM-001")
                .into());
            }
            if ordinal > 999 {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    "hole.ordinal",
                    "hole ordinal capacity exhausted",
                )
                .into());
            }
            let record_id = derived_op_id(op_id, serial)?;
            serial += 1;
            // The authoritative polygon is the engine's decision: the accepted member-hole
            // generator a hand-placed `add-hole` stores (the F06 member-hole amendment), or
            // the group's slot.
            let polygon_mm = hole.polygon_mm.clone();
            next.hole_records.push(MemberHoleRecord {
                operation_id: record_id,
                ordinal,
                kind: steel::model::command::MemberHoleKind::Hole,
                axis_point_mm: hole.axis_point_mm,
                axis_direction: hole.axis_direction,
                extent: hole.extent,
                polygon_mm,
                owner: Some(group),
            });
        }
        next.hole_records.sort_by_key(|r| r.ordinal);
        // The replay is the refusal gate: a hole that does not fit (a footprint past a wall
        // face's flat part, a blind range, a meeting with another record) refuses the whole
        // command, and the member keeps its last valid state.
        let profile = profiles(&next.profile)?;
        let body = evaluate_member(&next, profile)?;
        let quantities =
            member_quantities(&body, next.material.as_ref().map(&materials).transpose()?)?;
        let record = MemberRecord {
            authored: next.clone(),
            body,
            quantities,
        };
        changes.push(steel_layer::member_holes(
            part.to_string(),
            next.hole_records.clone(),
        ));
        changes.push(part_mesh_change(&record)?);
        parts.push(PartRecord::Member(Box::new(record)));
        footprint = footprint.union(Footprint::for_update(
            part, false, false, true, false, None,
        )?)?;
    }
    Ok(Followed {
        changes,
        footprint,
        parts,
    })
}

/// What writing the holes of bolt groups again changed.
pub(crate) struct Followed {
    /// The bolt groups, the hole records and the bodies of the changed parts.
    pub(crate) changes: Vec<Change>,
    /// What those changes write.
    pub(crate) footprint: Footprint,
    /// The parts whose holes were written, as they are now.
    pub(crate) parts: Vec<PartRecord>,
}

/// The A14.3 group `id` as the operation committed at `sequence` wrote it, together with the
/// state the revision before it held: the target may have existed as either form (a committed
/// upgrade was an A05 annotation before). `None` when that revision wrote no such group, so
/// the operation id belongs to another request.
fn group_at(
    store: &RevisionStore,
    sequence: u64,
    id: &ElementId,
    control: &Control,
) -> Result<Option<(bool, BoltGroupView)>, Refusal> {
    let at = store.open_at(sequence)?;
    let model = model_of(&open_base(&base_of(&at)?)?, control)?;
    let Some(group) = model.groups.into_iter().find(|g| g.id == *id) else {
        return Ok(None);
    };
    let existed_before = if sequence > 1 {
        let before = store.open_at(sequence - 1)?;
        let before_model = model_of(&open_base(&base_of(&before)?)?, control)?;
        // The edit's target may have existed as either form: a committed upgrade had it as an
        // A05 annotation in the revision before, so a retry of that upgrade must still replay.
        before_model.groups.iter().any(|g| g.id == *id)
            || before_model.bolts.iter().any(|b| b.id == *id)
    } else {
        false
    };
    Ok(Some((existed_before, group)))
}

/// Result of `create_bolt_group` and `update_bolt_group`.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupChange {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
    /// The placed groups of the resulting head.
    pub groups: Vec<BoltGroupView>,
}

/// Resolves the definition a command carries: its canonical resource must be exactly the
/// digest the command names, so the stored record and the pinned values cannot diverge.
fn definition_resource(
    definition: Option<&crate::definition::DefinitionRecord>,
    inputs: &BoltGroupInputs,
) -> Result<Option<Resource>, Refusal> {
    match (definition, &inputs.fastener) {
        (None, None) => Ok(None),
        (Some(definition), Some(fastener)) => {
            let resource = definition.resource()?;
            if resource.digest != fastener.digest {
                return Err(integrity(
                    "the command does not carry the resolved definition",
                ));
            }
            Ok(Some(resource))
        }
        _ => Err(integrity(
            "the command does not carry the resolved definition",
        )),
    }
}

/// Authors the A14.3 shape of one command's inputs and placement: the stored record
/// [`expected_spec`] decides, over the command's parts.
fn layer_group(
    inputs: &BoltGroupInputs,
    placed: &steel::engine::bolt::BoltGroupPlaced,
) -> LayerBoltGroup {
    let spec = expected_spec(inputs, placed);
    LayerBoltGroup {
        connects: inputs.parts.iter().map(|part| part.to_string()).collect(),
        fastener: spec.fastener,
        point1_mm: spec.point1_mm,
        point2_mm: spec.point2_mm,
        plane_normal_mm: spec.plane_normal_mm,
        rotation_rad: spec.rotation_rad,
        on_plane_mm: spec.on_plane_mm,
        depth_mm: spec.depth_mm,
        offset_start_mm: spec.offset_start_mm,
        spacing_mode: spec.spacing_mode,
        spacing_value_mm: spec.spacing_value_mm,
        spacings_mm: spec.spacings_mm,
        row_spacings_mm: spec.row_spacings_mm,
        length_mode: spec.length_mode,
        length_mm: spec.length_mm,
        washer_under_head: spec.washer_under_head,
        washer_under_nut: spec.washer_under_nut,
        hole_mode: spec.hole_mode,
        hole_clearance_mm: spec.hole_clearance_mm,
        cut_depth_mm: spec.cut_depth_mm,
        hole_diameter_mm: spec.hole_diameter_mm,
        hole_type: spec.hole_type,
        slot_length_mm: spec.slot_length_mm,
        slot_axis: spec.slot_axis,
    }
}

/// The authored create of one bolt group: its stored record over the command's parts, at the
/// identity pose. Shared by `create_bolt_group` and the elements import, which collects the
/// creates of a document into one revision.
pub(crate) fn created_group(
    command: &CreateBoltGroup,
    placed: &steel::engine::bolt::BoltGroupPlaced,
) -> Change {
    Change::Create(Element {
        id: command.new_id.to_string(),
        name: command.name.clone(),
        shape: steel_layer::bolt_group(layer_group(&command.inputs, placed)),
        placement: LayerPlacement {
            translation_mm: [0.0; 3],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        },
        material: None,
    })
}

/// The refusal of a plate a generated hole does not fit into: the plate was valid before the
/// hole, so the message names the bolt holes and not the plate's own fields.
pub(crate) fn generated_hole_refusal(mut error: CommandError) -> CommandError {
    if error.code == ErrorCode::InvalidArgument && error.field == "holes_mm" {
        error.message = "Bolt holes must fit inside the plate and stay clear of other holes. Check bolt spacing, offsets and clearance.";
    }
    error
}

/// Creates one A14.3 bolt group over 1 to 1024 existing parts and publishes the next revision,
/// or replays the operation. The resolved fastener definition is pinned in the same
/// transaction when the model does not hold it yet (bolt amendment section 6); with
/// `hole_mode = generate` the same transaction also writes one group-owned hole record per
/// crossing fastener on every connected plate (A14.4).
pub fn create_bolt_group(
    store: &RevisionStore,
    context: &BoltContext,
    command: &CreateBoltGroup,
    definition: Option<&crate::definition::DefinitionRecord>,
    hook: &mut dyn CommitHook,
) -> Result<GroupChange, Refusal> {
    command.validate_arguments()?;
    let resource = definition_resource(definition, &command.inputs)?;
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let model = model_of(&base_request, &control)?;
    let op_host = host_uuid(&context.op_id.to_string())?;
    // The ledger proves that the operation committed; what it committed is read from its own
    // revision, never from the head, so another group that happens to match is not a replay.
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        digest_of(b"the accepted request is decided from the operation's revision")
    })?;
    // The replay comparison needs the placement; a request that no longer places (its parts
    // moved away) is not a replay of anything, so a failure here just means "not the same".
    let expected = || {
        steel::engine::bolt::place_bolt_group_with_members(
            &command.inputs,
            &model.bounds,
            &model.faces,
            &model.member_inputs,
        )
        .map(|placed| expected_spec(&command.inputs, &placed))
        .ok()
    };
    let accepted = match (&prior, &recorded) {
        (PriorOp::Accepted { .. }, Some((_, sequence, _))) => {
            group_at(store, *sequence, &command.new_id, &control)?.map(|(_, group)| group)
        }
        _ => None,
    };
    let same = accepted.as_ref().is_some_and(|group| {
        expected().is_some_and(|expected| {
            group.name == command.name
                && group.parts == command.inputs.parts
                && group.spec == expected
        })
    });
    match prior {
        PriorOp::Accepted { .. } if same => {
            return Ok(GroupChange {
                replayed: true,
                revision: replay_summary(&head, recorded)?,
                footprint: None,
                changed_layers: Vec::new(),
                groups: model.groups,
            });
        }
        PriorOp::Accepted { .. } => {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        PriorOp::Unseen => {}
    }
    let (placed, footprint) = model.parts.create_bolt_group_with_members(
        command,
        &model.bounds,
        &model.faces,
        &model.member_inputs,
    )?;
    // The hole decision shares the transaction: generate writes one record per crossing
    // fastener on every plate and on every member whose stack a fastener crosses, none
    // writes no part (A14.4, the F06 member-hole amendment).
    admit_drilled(&model.folded, &command.inputs)?;
    let holes = steel::engine::bolt::generate_holes(
        &command.inputs,
        &placed.row(),
        &model.slabs,
        &model.placements,
        &model.members,
    )?;
    let member_holes = steel::engine::bolt::generate_member_holes(
        &command.inputs,
        &placed.row(),
        &placed.seats_mm,
        &model.member_inputs,
    )?;
    let (hole_writes, footprint) = if holes.is_empty() && member_holes.is_empty() {
        (Vec::new(), footprint)
    } else {
        hole_changes(
            context.op_id,
            command.new_id,
            &holes,
            &member_holes,
            &|_: &HoleRecord| true,
            &|_: &MemberHoleRecord| true,
            &base_request,
            &control,
            footprint,
        )?
    };
    let schema = schema_identity()?;
    // The definition is pinned in the same transaction unless the model already holds it.
    let mut resources = Vec::new();
    if let Some(resource) = resource.filter(|r| !model.definitions.contains_key(&r.digest)) {
        resources.push(resource);
    }
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let mut changes = vec![created_group(command, &placed)];
    changes.extend(hole_writes);
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources,
            changes,
        },
        &control,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed_layers = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint: command.content_fingerprint()?,
            prepared: &prepared,
            schema,
            project: &base.project,
            workspace: &base.workspace,
            revision_id: &context.revision_id,
            op: op_host,
            base_generation: base.generation,
            expected: &base.expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(GroupChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        groups: bolt_groups(store)?,
    })
}

/// Edits one A14.3 bolt group with the complete new inputs and publishes the next revision as
/// one atomic edit and one undo unit, or replays the operation. A stored A05 annotation group
/// is upgraded by supplying its placement inputs and a fastener; a `repin` supplies the
/// current library entry, which the model then follows.
pub fn update_bolt_group(
    store: &RevisionStore,
    context: &BoltContext,
    command: &UpdateBoltGroup,
    definition: Option<&crate::definition::DefinitionRecord>,
    hook: &mut dyn CommitHook,
) -> Result<GroupChange, Refusal> {
    update_bolt_group_on(store, context, command, definition, None, hook)
}

fn update_bolt_group_on(
    store: &RevisionStore,
    context: &BoltContext,
    command: &UpdateBoltGroup,
    definition: Option<&crate::definition::DefinitionRecord>,
    expected: Option<ContentDigest>,
    hook: &mut dyn CommitHook,
) -> Result<GroupChange, Refusal> {
    command.validate_arguments()?;
    let resource = definition_resource(definition, &command.inputs)?;
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    // Compare the preview pin on the very base whose expected head guards publication.
    if let Some(expected) = expected
        && head.as_ref().map(|r| r.info().manifest_digest()) != Some(expected)
    {
        return Err(Refusal::new(
            ErrorCode::BaseRevisionMismatch,
            "the model changed since preview; reopen the component",
        ));
    }
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let model = model_of(&base_request, &control)?;
    // Resolve the owner again on the pinned base. Only the station pattern
    // and gauge may change. Keep the request fingerprint bound to the owner.
    let fingerprint = command.content_fingerprint()?;
    let mut authorized = None;
    let mut layout = command.clone();
    let mut bound = None;
    let mut anchored = None;
    let mut dependencies = Footprint::default();
    if !model.groups.iter().any(|g| g.id == command.target_id) {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        let prims = read_prims(&reader, &opened.context, &control)?;
        for record in beamcraft_layer_engine::authored::record::read_records(&prims)? {
            if record.id == command.target_id
                && let beamcraft_model::record::RecordPayload::EndPlate(ep) = record.payload
            {
                let OwnerLayout {
                    layout: narrowed,
                    owner,
                    end_plate,
                    prims,
                } = owner_layout(&model, command, (ep, prims))?;
                authorized = Some(owner);
                bound = Some((end_plate, prims));
                layout = narrowed;
                break;
            }
            if record.id == command.target_id
                && let beamcraft_model::record::RecordPayload::BasePlate(bp) = record.payload
            {
                let group = model
                    .groups
                    .iter()
                    .find(|g| g.id == bp.anchors)
                    .ok_or_else(|| integrity("base plate lost its anchor group"))?;
                let mut allowed = group
                    .spec
                    .stored_inputs(group.parts.clone(), &model.definitions)?;
                allowed.spacing = command.inputs.spacing.clone();
                allowed.row_spacings_mm = command.inputs.row_spacings_mm.clone();
                if command.name.is_some()
                    || allowed != command.inputs
                    || allowed.row_spacings_mm.len() != 1
                {
                    return Err(Refusal::new(
                        ErrorCode::InvalidArgument,
                        "a base plate edit accepts only anchor station spacing and one gauge",
                    ));
                }
                anchored = Some((bp, prims));
                authorized = Some(record.id);
                layout.target_id = bp.anchors;
                layout.validate_arguments()?;
                break;
            }
        }
    }
    let command = &layout;
    // The target is a placed group of this slice or a stored A05 annotation group (the
    // upgrade of the amendment section 6); either way the identity must exist.
    if !model.groups.iter().any(|g| g.id == command.target_id)
        && !model.bolts.iter().any(|b| b.id == command.target_id)
    {
        return Err(CommandError::new(
            ErrorCode::NotFound,
            "target_id",
            "no bolt group of this identity is in the head revision",
        )
        .into());
    }
    let op_host = host_uuid(&context.op_id.to_string())?;
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        digest_of(b"the accepted request is decided from the operation's revision")
    })?;
    // The recorded answer is the original request, not this one: the owner target is
    // part of the request fingerprint, so a retry that names another target reuses
    // the id and must refuse instead of replaying the owner's edit.
    let recorded_request = match &prior {
        PriorOp::Accepted { .. } => crate::command_evidence::accepted(store, &op_host)?
            .map(|(evidence, _)| evidence.fingerprint),
        PriorOp::Unseen => None,
    };
    // A request that no longer places is not a replay of anything (see the create).
    let expected = || {
        steel::engine::bolt::place_bolt_group_with_members(
            &command.inputs,
            &model.bounds,
            &model.faces,
            &model.member_inputs,
        )
        .map(|placed| expected_spec(&command.inputs, &placed))
        .ok()
    };
    let accepted = match (&prior, &recorded) {
        (PriorOp::Accepted { .. }, Some((_, sequence, _))) => {
            group_at(store, *sequence, &command.target_id, &control)?
        }
        _ => None,
    };
    let same = recorded_request.is_some_and(|recorded| recorded == fingerprint)
        && accepted.is_some_and(|(existed_before, group)| {
            existed_before
                && expected().is_some_and(|expected| {
                    group.parts == command.inputs.parts
                        && group.spec == expected
                        && command
                            .name
                            .as_deref()
                            .is_none_or(|name| group.name == name)
                })
        });
    match prior {
        PriorOp::Accepted { .. } if same => {
            return Ok(GroupChange {
                replayed: true,
                revision: replay_summary(&head, recorded)?,
                footprint: None,
                changed_layers: Vec::new(),
                groups: model.groups,
            });
        }
        PriorOp::Accepted { .. } => {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        PriorOp::Unseen => {}
    }
    // The role-state check runs after the replay decision, so an accepted operation
    // stays idempotent: an approval that arrived after the fact cannot turn a retry
    // of that operation into a refusal.
    if let Some((owner, (ep, prims))) = authorized.as_ref().zip(bound.as_ref()) {
        dependencies = crate::record::end_plate_reads(prims, *ep, *owner)?;
    }
    if let Some((owner, (bp, prims))) = authorized.as_ref().zip(anchored.as_ref()) {
        dependencies = crate::record::base_plate_reads(prims, *bp, *owner)?;
    }
    let (placed, footprint) = model.parts.update_bolt_group_with_members(
        command,
        &model.bounds,
        &model.faces,
        &model.member_inputs,
    )?;
    // Editing regenerates the holes (bolt amendment section 6): the new decision replaces the
    // group's old records in the same transaction, and turning generate off removes them. A
    // group that never generated and stays quiet touches no part.
    admit_drilled(&model.folded, &command.inputs)?;
    let holes = steel::engine::bolt::generate_holes(
        &command.inputs,
        &placed.row(),
        &model.slabs,
        &model.placements,
        &model.members,
    )?;
    let member_holes = steel::engine::bolt::generate_member_holes(
        &command.inputs,
        &placed.row(),
        &placed.seats_mm,
        &model.member_inputs,
    )?;
    let generated_before = model
        .groups
        .iter()
        .find(|g| g.id == command.target_id)
        .is_some_and(|g| matches!(g.spec.hole_mode.as_str(), "generate" | "only"));
    let (hole_writes, footprint) =
        if holes.is_empty() && member_holes.is_empty() && !generated_before {
            (Vec::new(), footprint)
        } else {
            hole_changes(
                context.op_id,
                command.target_id,
                &holes,
                &member_holes,
                &|record: &HoleRecord| record.owner != Some(command.target_id),
                &|record: &MemberHoleRecord| record.owner != Some(command.target_id),
                &base_request,
                &control,
                footprint,
            )?
        };
    let schema = schema_identity()?;
    let mut resources = Vec::new();
    if let Some(resource) = resource.filter(|r| !model.definitions.contains_key(&r.digest)) {
        resources.push(resource);
    }
    // The scoped author routes this write through the workspace's authorized section/zone
    // layers (U19), the same way creation does; the classic targets are the unscoped shape.
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let mut changes = vec![steel_layer::replace_bolt_group(
        command.target_id.to_string(),
        layer_group(&command.inputs, &placed),
    )];
    // A rename is label state of the same element (the `bim:name` attribute and the prim's
    // display name), authored in the same transaction as the replaced record.
    if let Some(name) = &command.name {
        changes.push(Change::Label {
            id: command.target_id.to_string(),
            name: name.clone(),
        });
    }
    changes.extend(hole_writes);
    let footprint = footprint.union(dependencies)?;
    let prepared = author.prepare_layout(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources,
            changes,
        },
        &control,
        authorized,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed_layers = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint,
            prepared: &prepared,
            schema,
            project: &base.project,
            workspace: &base.workspace,
            revision_id: &context.revision_id,
            op: op_host,
            base_generation: base.generation,
            expected: &base.expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(GroupChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        groups: bolt_groups(store)?,
    })
}

/// An `end_plate_v1` record read on the pinned base, with the prims of its roles.
pub(crate) type BoundEndPlate = (
    beamcraft_model::record::EndPlate,
    Vec<beamcraft_layer_engine::Prim>,
);

/// An `end_plate_v1` owner edit resolved on the pinned base: the layout the owned group
/// re-places with, the owner and the bound record with the prims its roles were read from.
struct OwnerLayout {
    /// Aimed at the owned group; only its station pattern and gauge differ from the stored ones.
    layout: UpdateBoltGroup,
    /// The persistent record that authorizes the layout write.
    owner: ElementId,
    /// The bound record.
    end_plate: beamcraft_model::record::EndPlate,
    /// The prims of the pinned base the role state is read from.
    prims: Vec<beamcraft_layer_engine::Prim>,
}

/// Reads the `end_plate_v1` record `target` names on the pinned base, with the prims of its
/// roles; `None` when no record of that kind carries the identity.
pub(crate) fn end_plate_owner(
    base_request: &OpenRequest,
    control: &Control,
    target: ElementId,
) -> Result<Option<BoundEndPlate>, Refusal> {
    let mut reader = Reader::default();
    let opened = reader.open(base_request.clone(), control)?;
    let prims = read_prims(&reader, &opened.context, control)?;
    for record in beamcraft_layer_engine::authored::record::read_records(&prims)? {
        if record.id == target
            && let beamcraft_model::record::RecordPayload::EndPlate(end_plate) = record.payload
        {
            return Ok(Some((end_plate, prims)));
        }
    }
    Ok(None)
}

/// Narrows an edit that targets an `end_plate_v1` owner to the owned group's layout. Only the
/// station pattern and the single gauge may differ from the group's stored inputs.
fn owner_layout(
    model: &Model,
    command: &UpdateBoltGroup,
    bound: BoundEndPlate,
) -> Result<OwnerLayout, Refusal> {
    let (end_plate, prims) = bound;
    let group = model
        .groups
        .iter()
        .find(|g| g.id == end_plate.group)
        .ok_or_else(|| integrity("end plate lost its bolt group"))?;
    let mut allowed = group
        .spec
        .stored_inputs(group.parts.clone(), &model.definitions)?;
    allowed.spacing = command.inputs.spacing.clone();
    allowed.row_spacings_mm = command.inputs.row_spacings_mm.clone();
    if command.name.is_some() || allowed != command.inputs || allowed.row_spacings_mm.len() != 1 {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "an end plate edit accepts only station spacing and one gauge",
        ));
    }
    let mut layout = command.clone();
    layout.target_id = end_plate.group;
    layout.validate_arguments()?;
    Ok(OwnerLayout {
        layout,
        owner: command.target_id,
        end_plate,
        prims,
    })
}

/// The complete inputs of an end plate owner's group with only the station intervals and the
/// single gauge replaced: what the supported owner edit re-places.
fn owned_inputs(
    group: &BoltGroupView,
    definitions: &BTreeMap<ContentDigest, crate::definition::DefinitionRecord>,
    spacings_mm: Vec<f64>,
    gauge_mm: f64,
) -> Result<BoltGroupInputs, Refusal> {
    let mut inputs = group.spec.stored_inputs(group.parts.clone(), definitions)?;
    inputs.spacing = BoltSpacing::Spacings(spacings_mm);
    inputs.row_spacings_mm = vec![gauge_mm];
    Ok(inputs)
}

/// Applies one end plate owner edit: the longitudinal station intervals and the single
/// transverse gauge of its drilling, in one revision through [`update_bolt_group`] or as that
/// operation's replay. Every other stored value of the owned group is kept.
pub fn edit_end_plate(
    store: &RevisionStore,
    context: &BoltContext,
    manifest: ContentDigest,
    owner: ElementId,
    spacings_mm: Vec<f64>,
    gauge_mm: f64,
    hook: &mut dyn CommitHook,
) -> Result<GroupChange, Refusal> {
    let end_plate = crate::record::records(store)?
        .into_iter()
        .find_map(|record| {
            let beamcraft_model::record::RecordPayload::EndPlate(end_plate) = record.payload else {
                return None;
            };
            (record.id == owner).then_some(end_plate)
        })
        .ok_or_else(|| {
            Refusal::new(ErrorCode::NotFound, "no end plate record has this identity")
        })?;
    let group = bolt_groups(store)?
        .into_iter()
        .find(|g| g.id == end_plate.group)
        .ok_or_else(|| integrity("end plate lost its bolt group"))?;
    let definition = pinned_fastener(store, &group.spec)?;
    let command = UpdateBoltGroup {
        target_id: owner,
        name: None,
        inputs: owned_inputs(
            &group,
            &crate::definition::head_definitions(store)?,
            spacings_mm,
            gauge_mm,
        )?,
    };
    update_bolt_group_on(
        store,
        context,
        &command,
        definition.as_ref(),
        Some(manifest),
        hook,
    )
}

/// What an end plate owner edit would drill, decided on one verified head and not written.
#[derive(Debug, Clone, PartialEq)]
pub struct EndPlateSolved {
    /// Stations along the row, one more than the stored intervals.
    pub stations: usize,
    /// Columns across the row, one more than the single gauge.
    pub columns: usize,
    /// The expanded longitudinal intervals the edit stores, in millimetres.
    pub spacings_mm: Vec<f64>,
    /// The resolved shank length, in millimetres.
    pub length_mm: f64,
    /// The holes the connected plates own: each plate and its clockwise local polygon.
    pub plate_holes: Vec<steel::engine::bolt::GeneratedHole>,
    /// The holes the connected members own: each member and its record in the member frame.
    pub member_holes: Vec<GeneratedMemberHole>,
}

/// Decides one end plate owner edit against the verified head without writing anything: the
/// owner resolution, role state, placement and hole decisions [`update_bolt_group`] commits
/// with. The commit decides again on its own base, so a solve is a preview, never a promise.
pub fn solve_end_plate(
    store: &RevisionStore,
    context: &BoltContext,
    owner: ElementId,
    spacings_mm: Vec<f64>,
    gauge_mm: f64,
) -> Result<EndPlateSolved, Refusal> {
    let control = control();
    let (_, base) = load_base(store, &context.project, &context.workspace)?;
    let base_request = open_base(&base)?;
    let model = model_of(&base_request, &control)?;
    let bound = end_plate_owner(&base_request, &control, owner)?.ok_or_else(|| {
        Refusal::new(ErrorCode::NotFound, "no end plate record has this identity")
    })?;
    let group = model
        .groups
        .iter()
        .find(|g| g.id == bound.0.group)
        .ok_or_else(|| integrity("end plate lost its bolt group"))?;
    let command = UpdateBoltGroup {
        target_id: owner,
        name: None,
        inputs: owned_inputs(group, &model.definitions, spacings_mm, gauge_mm)?,
    };
    command.validate_arguments()?;
    let OwnerLayout {
        layout,
        owner,
        end_plate,
        prims,
    } = owner_layout(&model, &command, bound)?;
    // The joint's role state refuses exactly as the commit does.
    crate::record::end_plate_reads(&prims, end_plate, owner)?;
    let (placed, _) = model.parts.update_bolt_group_with_members(
        &layout,
        &model.bounds,
        &model.faces,
        &model.member_inputs,
    )?;
    admit_drilled(&model.folded, &layout.inputs)?;
    let plate_holes = steel::engine::bolt::generate_holes(
        &layout.inputs,
        &placed.row(),
        &model.slabs,
        &model.placements,
        &model.members,
    )?;
    let member_holes = steel::engine::bolt::generate_member_holes(
        &layout.inputs,
        &placed.row(),
        &placed.seats_mm,
        &model.member_inputs,
    )?;
    // The bearings are in group order, station by station and column by column.
    let stations = placed.spacings_mm.len().saturating_add(1);
    Ok(EndPlateSolved {
        stations,
        columns: placed.bearings_mm.len() / stations,
        spacings_mm: placed.spacings_mm,
        length_mm: placed.length_mm,
        plate_holes,
        member_holes,
    })
}

/// Creates one bolt group between two existing parts and publishes the next revision, or replays
/// the operation.
///
/// Steps, each failing closed: open and verify the head; decide replay from the host ledger and
/// the head state; decide the identity, the parts' kinds and the reachability with the engine;
/// author with U02; check the layer engine's writes against the declared footprint; commit
/// through U06/U07 with the strict verifier.
pub fn create_bolt(
    store: &RevisionStore,
    context: &BoltContext,
    command: &CreateBolt,
    hook: &mut dyn CommitHook,
) -> Result<BoltChange, Refusal> {
    command.validate_arguments()?;
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let model = model_of(&base_request, &control)?;
    let op_host = host_uuid(&context.op_id.to_string())?;
    // The ledger proves that the operation committed; what it committed is read from its own
    // revision, never from the head, so another group that happens to match is not a replay.
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        digest_of(b"the accepted request is decided from the operation's revision")
    })?;
    let accepted = match (&prior, &recorded) {
        (PriorOp::Accepted { .. }, Some((_, sequence, _))) => {
            created_by(store, *sequence, &command.new_id, &control)?
        }
        _ => None,
    };
    let same = accepted.as_ref().is_some_and(|b| {
        b.name == command.name
            && b.main == command.main_id
            && b.secondary == command.secondary_id
            && b.spec == command.bolt
    });
    match prior {
        PriorOp::Accepted { .. } if same => {
            return Ok(BoltChange {
                replayed: true,
                revision: replay_summary(&head, recorded)?,
                footprint: None,
                changed_layers: Vec::new(),
                bolts: model.bolts,
            });
        }
        PriorOp::Accepted { .. } => {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        PriorOp::Unseen => {}
    }
    let footprint = model.parts.create_bolt(command, &model.bounds)?;
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes: vec![Change::Create(Element {
                id: command.new_id.to_string(),
                name: command.name.clone(),
                shape: steel_layer::bolt(LayerBolt {
                    connects: [
                        command.main_id.to_string(),
                        command.secondary_id.to_string(),
                    ],
                    diameter_mm: command.bolt.diameter_mm,
                    count: command.bolt.count,
                    pitch_mm: command.bolt.pitch_mm,
                    origin_mm: command.bolt.origin_mm,
                    direction_mm: command.bolt.direction_mm,
                }),
                placement: LayerPlacement {
                    translation_mm: [0.0; 3],
                    orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                material: None,
            })],
        },
        &control,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed_layers = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint: command.content_fingerprint()?,
            prepared: &prepared,
            schema,
            project: &base.project,
            workspace: &base.workspace,
            revision_id: &context.revision_id,
            op: op_host,
            base_generation: base.generation,
            expected: &base.expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(BoltChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        bolts: bolts(store)?,
    })
}

/// The bolt groups that follow a part one `update-element` moves (issue 544), as extra
/// changes and footprint of the same edit: the fasteners belong to the group's main part.
///
/// The moved part's world geometry is carried by the rigid delta `new · old⁻¹`. A group whose
/// main part (`parts[0]`) moves follows it rigidly, its row points and plane normal carried by
/// the delta; a group whose other part moves keeps its fasteners where they are. Either way
/// every group over the part is re-placed against the moved geometry and its generated holes
/// are regenerated in the same transaction, so the stored node never comes apart: a part that
/// no longer crosses the row, or a generated hole the engine cannot place (a shank axis too
/// oblique to the moved plate), refuses the whole edit with nothing written. A mirror is not rigid and refuses on a bolted
/// part. `moved_plate` is the moved part's patched authored record when it is a plate. The groups
/// `beside` are left alone: the operation edits them itself.
#[allow(clippy::too_many_arguments)]
pub(crate) fn follow_moved_part(
    base_request: &OpenRequest,
    control: &Control,
    op_id: OpId,
    moved: ElementId,
    old: &Placement,
    new: &Placement,
    mirrored: bool,
    reshaped: bool,
    moved_plate: Option<&steel::engine::command::AuthoredPlate>,
    beside: &BTreeSet<ElementId>,
) -> Result<Followed, Refusal> {
    use steel::engine::transform::{placement_to_local, placement_to_world};
    let mut model = model_of(base_request, control)?;
    let groups: Vec<BoltGroupView> = model
        .groups
        .iter()
        .filter(|g| g.parts.contains(&moved) && !beside.contains(&g.id))
        .cloned()
        .collect();
    if groups.is_empty() {
        return Ok(Followed {
            changes: Vec::new(),
            footprint: Footprint::from_entries(&[], &[])?,
            parts: Vec::new(),
        });
    }
    if mirrored {
        return Err(CommandError::new(
            ErrorCode::DependencyConflict,
            "target_id",
            "a bolted part cannot be mirrored; edit or delete its bolt group first",
        )
        .into());
    }
    if reshaped {
        return Err(CommandError::new(
            ErrorCode::DependencyConflict,
            "target_id",
            "move a bolted part and change its shape or material in separate edits",
        )
        .into());
    }
    let carry = |p: [f64; 3]| placement_to_world(new, placement_to_local(old, p));
    let carry_vector = |v: [f64; 3]| {
        let (a, b) = (carry([0.0; 3]), carry(v));
        [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
    };
    // The moved part's world geometry: every face vertex and every corner of its box carried
    // by the delta (the carried box's bounds stay conservative under a rotation).
    if let Some(faces) = model.faces.get_mut(&moved) {
        for triangle in faces.iter_mut() {
            for vertex in triangle.iter_mut() {
                *vertex = carry(*vertex);
            }
        }
    }
    if let Some([min, max]) = model.bounds.get(&moved).copied() {
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for x in [min[0], max[0]] {
            for y in [min[1], max[1]] {
                for z in [min[2], max[2]] {
                    let c = carry([x, y, z]);
                    for ((lo, hi), value) in low.iter_mut().zip(high.iter_mut()).zip(c) {
                        *lo = lo.min(value);
                        *hi = hi.max(value);
                    }
                }
            }
        }
        model.bounds.insert(moved, [low, high]);
    }
    model.placements.insert(moved, *new);
    // The moved member's decision facts follow the same rigid delta: its world frame axes
    // and origin are carried as vectors and points, and its faces are the carried ones. The
    // element frame and the straight flag do not move.
    if let Some(input) = model.member_inputs.get_mut(&moved) {
        input.frame = [
            carry_vector(input.frame[0]),
            carry_vector(input.frame[1]),
            carry_vector(input.frame[2]),
        ];
        input.origin_mm = carry(input.origin_mm);
        if let Some(carried) = model.faces.get(&moved) {
            input.faces = carried.clone();
        }
    }
    let mut changes = Vec::new();
    let mut footprint = Footprint::from_entries(&[], &[])?;
    let mut owned_holes = Vec::new();
    let mut owned_member_holes = Vec::new();
    let mut regenerating = BTreeSet::new();
    for group in &groups {
        let spec = &group.spec;
        let follows = group.parts.first() == Some(&moved);
        let mut inputs = spec.stored_inputs(group.parts.clone(), &model.definitions)?;
        if follows {
            inputs.point1_mm = carry(spec.point1_mm);
            inputs.point2_mm = carry(spec.point2_mm);
            inputs.plane_normal_mm = carry_vector(spec.plane_normal_mm);
        }
        let command = UpdateBoltGroup {
            target_id: group.id,
            name: None,
            inputs,
        };
        let (placed, group_footprint) = model.parts.refit_bolt_group(
            &command,
            &model.bounds,
            &model.faces,
            &model.member_inputs,
            spec.length_mm,
        )?;
        footprint = footprint.union(group_footprint)?;
        admit_drilled(&model.folded, &command.inputs)?;
        let holes = steel::engine::bolt::generate_holes(
            &command.inputs,
            &placed.row(),
            &model.slabs,
            &model.placements,
            &model.members,
        )?;
        let member_holes = steel::engine::bolt::generate_member_holes(
            &command.inputs,
            &placed.row(),
            &placed.seats_mm,
            &model.member_inputs,
        )?;
        if !holes.is_empty()
            || !member_holes.is_empty()
            || matches!(spec.hole_mode.as_str(), "generate" | "only")
        {
            regenerating.insert(group.id);
            owned_holes.extend(holes.into_iter().map(|hole| (group.id, hole)));
            owned_member_holes.extend(member_holes.into_iter().map(|hole| (group.id, hole)));
        }
        changes.push(steel_layer::replace_bolt_group(
            group.id.to_string(),
            layer_group(&command.inputs, &placed),
        ));
    }
    let mut parts = Vec::new();
    if !regenerating.is_empty() {
        let owned: Vec<_> = owned_holes.iter().map(|(g, h)| (*g, h)).collect();
        let member_owned: Vec<_> = owned_member_holes.iter().map(|(g, h)| (*g, h)).collect();
        let written = regenerated_holes(
            op_id,
            &owned,
            &member_owned,
            &regenerating,
            &|record: &HoleRecord| !record.owner.is_some_and(|o| regenerating.contains(&o)),
            &|record: &MemberHoleRecord| !record.owner.is_some_and(|o| regenerating.contains(&o)),
            base_request,
            control,
            footprint,
            moved_plate,
        )?;
        footprint = written.footprint;
        changes.extend(written.changes);
        parts = written.parts;
    }
    // A member's holes were written on the member as it stood before the move.
    for part in &mut parts {
        if let PartRecord::Member(member) = part
            && member.authored.id == moved
        {
            member.authored.placement = *new;
        }
    }
    Ok(Followed {
        changes,
        footprint,
        parts,
    })
}

/// Re-places one bolt group with `inputs` over a plate the same command reshapes, and
/// regenerates the group's holes on the plate's new outline: the drilling an owner edit of an
/// end plate's extensions writes (issue 965). `reshaped` is the plate as that command rewrites
/// it; the group's own records are dropped and every other record of the plate is kept. The
/// placement and hole decisions read the reshaped plate before its holes, as a member is
/// measured, so a station beyond the old outline finds the plate.
pub(crate) fn redrill_reshaped(
    base_request: &OpenRequest,
    control: &Control,
    op_id: OpId,
    group: ElementId,
    inputs: BoltGroupInputs,
    reshaped: &steel::engine::command::AuthoredPlate,
) -> Result<Followed, Refusal> {
    let mut model = model_of(base_request, control)?;
    let mesh = crate::plate::kernel_mesh(&steel::engine::command::evaluate_plate(reshaped)?.solid)?;
    let mut geometry = Geometry {
        bounds: std::mem::take(&mut model.bounds),
        faces: std::mem::take(&mut model.faces),
        placements: std::mem::take(&mut model.placements),
        members: std::mem::take(&mut model.members),
        slabs: std::mem::take(&mut model.slabs),
        folded: std::mem::take(&mut model.folded),
        member_inputs: std::mem::take(&mut model.member_inputs),
    };
    stage_plate(&mut geometry, reshaped, &Some(mesh), Framed::Refuse)?;
    let Geometry {
        bounds,
        faces,
        placements,
        members,
        slabs,
        folded,
        member_inputs,
    } = geometry;
    model.bounds = bounds;
    model.faces = faces;
    model.placements = placements;
    model.members = members;
    model.slabs = slabs;
    model.folded = folded;
    model.member_inputs = member_inputs;
    let command = UpdateBoltGroup {
        target_id: group,
        name: None,
        inputs,
    };
    let (placed, footprint) = model.parts.update_bolt_group_with_members(
        &command,
        &model.bounds,
        &model.faces,
        &model.member_inputs,
    )?;
    admit_drilled(&model.folded, &command.inputs)?;
    let holes = steel::engine::bolt::generate_holes(
        &command.inputs,
        &placed.row(),
        &model.slabs,
        &model.placements,
        &model.members,
    )?;
    let member_holes = steel::engine::bolt::generate_member_holes(
        &command.inputs,
        &placed.row(),
        &placed.seats_mm,
        &model.member_inputs,
    )?;
    let owned: Vec<_> = holes.iter().map(|hole| (group, hole)).collect();
    let member_owned: Vec<_> = member_holes.iter().map(|hole| (group, hole)).collect();
    let written = regenerated_holes(
        op_id,
        &owned,
        &member_owned,
        &BTreeSet::from([group]),
        &|record: &HoleRecord| record.owner != Some(group),
        &|record: &MemberHoleRecord| record.owner != Some(group),
        base_request,
        control,
        footprint,
        Some(reshaped),
    )?;
    let mut changes = vec![steel_layer::replace_bolt_group(
        group.to_string(),
        layer_group(&command.inputs, &placed),
    )];
    changes.extend(written.changes);
    Ok(Followed {
        changes,
        footprint: written.footprint,
        parts: written.parts,
    })
}
