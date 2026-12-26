// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! P01 adapter: the first end-to-end plate, from `CreatePlate` to a committed USD revision and
//! back.
//!
//! The engine (`beamcraft-engine`) validates the command and builds the kernel body; this module
//! is the thin wiring that the module table assigns to the application layer, because only the
//! application may link both the layer engine (USD authoring and reading) and the host
//! (revision store, ledger). It computes no geometry:
//!
//! ```text
//! CreatePlate --engine--> authored state + kernel body + footprint
//!   --layer engine (U02)--> model layer + derived layer bytes (standard USD, no plugin)
//!   --host (U06/U07)--> blobs, intent, verified U03 index, atomic root switch, outcome
//! reopen: verified revision --layer engine (U01/U03)--> authored plates --engine--> snapshot
//! ```
//!
//! # Scope and honesty
//!
//! * One implicit personal workspace per store: project and workspace identities are taken from
//!   the first revision (or supplied for the first one), the generation is the head's plus one.
//!   `CreatePlate` and `CommitWorkspace` are fused: a successful call is a published revision.
//!   Explicit personal workspaces, publication and durable undo/redo live in `workspace` and
//!   `history`; this adapter commits commands to the store supplied by its caller.
//! * The layer engine runs **in this process**, as every USD read and write does (U17). A
//!   hostile or corrupt layer is an ordinary refusal under the layer engine's size and depth
//!   budgets, and the project's own layers are verified by SHA-256 before they are parsed.
//! * Replay (`op_id`): the host ledger identifies the committed operation. Command adapters
//!   compare its recorded request or operation revision, so later edits cannot substitute a
//!   different request for an accepted identity.
//! * Stored quantities are checked against fresh engine evaluation when a revision is opened.

use crate::definition::{
    DefinitionRecord, decode_definitions, definition_digest, material_lookup, profile_lookup,
};
use crate::level::levels_of;
use crate::publication::{PublishRequest, publish_revision};
use beamcraft_engine::footprint::{Entry, Footprint, Group, Target};
use beamcraft_engine::level::Levels;
use beamcraft_engine::solid::SolidMesh;
use beamcraft_engine::{Limits, SceneElement, ViewPin, ViewSnapshot};
use beamcraft_host::ledger::Outcome;
use beamcraft_host::revision::{
    CommitHook, CommitOutcome, ContentRejection, ContentVerifier, IndexEvidence, LayerRole,
    Manifest, Revision, RevisionError, RevisionStore, Uuid7, VerifyRequest,
};
use beamcraft_layer_engine::authored::{
    Change, Element, Group as LayerGroup, Placement as LayerPlacement, Prepare, Prepared,
    StoredQuantities, project_record, schema_identity,
};
use beamcraft_layer_engine::index::Completeness;
use beamcraft_layer_engine::{Asset, Control, Opened, Prim, Reader, Value};
use beamcraft_model::descriptor::{ConnectionPlacement, ConnectionRecord};
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use session::pipeline::{
    Base, ROOT_LAYER, RevisionSummary, base_of, control, digest_of, host_uuid, initial_pin,
    integrity, load_base, open_base, open_request, summarize, summarize_manifest,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use steel::engine::command::AuthoredPlate;
use steel::engine::committed::{
    BodyCache, MemberRecord, PlateRecord, evaluate_committed_members_cached, ids,
    scene_elements_with_members,
};
use steel::engine::member::AuthoredMember;
use steel::engine::plate_draft::{UnsupportedPlate, evaluate_committed_drafts_cached};
use steel::engine::quantity::{
    Assessment, Freshness, QuantityRecord, StoredRecord, assess, is_superseded_algorithm,
};
use steel::engine::transaction::{Admission, PriorOp, admit_create_plate};
use steel::layer as steel_layer;
use steel::layer::PlateShape;
use steel::model::command::{
    BendRecord, BendSpec, CreatePlate, CutRecord, HoleExtent, HoleKind, HoleRecord, KeepSide,
    MAX_BENDS, MemberHoleRecord, MemberKind, PlateSide, SectionDepthPosition, SectionPlacement,
    SectionPlanePosition,
};

/// Derived mesh as read back from a derived layer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DerivedMesh {
    pub(crate) points: Vec<[f32; 3]>,
    pub(crate) counts: Vec<i64>,
    pub(crate) indices: Vec<i64>,
    pub(crate) shape_key: String,
    orientation: String,
    subdivision: String,
    /// The quantity record stored beside the mesh, if any. Not part of the geometry.
    pub(crate) stored: Option<StoredRecord>,
}

impl DerivedMesh {
    /// Whether two meshes are the same geometry, whatever quantity record they carry.
    fn same_geometry(&self, other: &Self) -> bool {
        self.points == other.points
            && self.counts == other.counts
            && self.indices == other.indices
            && self.shape_key == other.shape_key
            && self.orientation == other.orientation
            && self.subdivision == other.subdivision
    }
}

/// How a prim authors its placement (E02: a proxy's pose is read from here).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlacementRead {
    /// The prim authors no transform at all.
    Absent,
    /// Exactly a translation and an orientation, as the F04 pose.
    Rigid(beamcraft_model::command::Placement),
    /// Any other transform form (a scale, a different operation order, a missing half).
    Other,
}

/// The published mesh of an element the kernel does not know (E02: kept for its proxy). Triangles
/// only, indices checked against the points; anything else is not a usable mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedMesh {
    /// Points in their stored order, element-local millimetres.
    pub points: Vec<[f32; 3]>,
    /// Zero-based vertex indices of each triangle in their stored order.
    pub triangles: Vec<[u32; 3]>,
}

pub(crate) fn published_mesh(mesh: &DerivedMesh) -> Option<PublishedMesh> {
    if mesh.points.is_empty()
        || mesh.counts.is_empty()
        || mesh.counts.iter().any(|c| *c != 3)
        || mesh.indices.len() != mesh.counts.len().checked_mul(3)?
        || mesh.points.iter().flatten().any(|v| !v.is_finite())
    {
        return None;
    }
    let triangles = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|&[a, b, c]| {
            let index = |v: i64| {
                u32::try_from(v)
                    .ok()
                    .filter(|i| usize::try_from(*i).is_ok_and(|i| i < mesh.points.len()))
            };
            Some([index(a)?, index(b)?, index(c)?])
        })
        .collect::<Option<Vec<_>>>()?;
    Some(PublishedMesh {
        points: mesh.points.clone(),
        triangles,
    })
}

/// The common facts of one element prim, whatever its kind (E02: kinds without a mapping are
/// exported as proxies and need a name, a pose and the lifecycle). Levels are not listed.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementMeta {
    /// The `bim:elementKind` token, `unknown` when the prim authors none.
    pub kind: String,
    /// `bim:name`, when authored as a string.
    pub name: Option<String>,
    /// `bim:schemaVersion`, when authored.
    pub schema_version: Option<String>,
    /// `bim:geometryMode`, when authored.
    pub geometry_mode: Option<String>,
    /// Whether `bim:isDeactivated` is true or the prim is inactive.
    pub deactivated: bool,
    /// The authored placement.
    pub placement: PlacementRead,
    /// The assembly this element is a part of (`bim:partOf`).
    pub part_of: Option<ElementId>,
    /// Authored integer part class (`steel:class`) on classed steel elements.
    pub class: Option<i32>,
    /// The published mesh of an element whose kind the kernel does not know, when it has a usable
    /// one. Plates, beams and columns carry `None`: their mesh is the kernel's.
    pub mesh: Option<PublishedMesh>,
}

fn placement_read(prim: &Prim) -> PlacementRead {
    let translation = property(prim, "xformOp:translate").and_then(numbers::<3>);
    let orient = property(prim, "xformOp:orient").and_then(numbers::<4>);
    let order = property(prim, "xformOpOrder");
    let order_is_pose = match order {
        Some(Value::Array(items)) => {
            items.iter().filter_map(text).collect::<Vec<_>>()
                == ["xformOp:translate", "xformOp:orient"]
        }
        _ => false,
    };
    let other_ops = prim.properties.iter().any(|p| {
        p.name.starts_with("xformOp:")
            && !matches!(p.name.as_str(), "xformOp:translate" | "xformOp:orient")
    });
    match (translation, orient, order.is_some(), other_ops) {
        (None, None, false, false) => PlacementRead::Absent,
        (Some(t), Some([w, x, y, z]), true, false) if order_is_pose => {
            PlacementRead::Rigid(beamcraft_model::command::Placement {
                translation_mm: t,
                orientation_xyzw: [x, y, z, w],
            })
        }
        _ => PlacementRead::Other,
    }
}

fn element_meta(
    prim: &Prim,
    kind: &str,
    by_path: &BTreeMap<&str, ElementId>,
    mesh: Option<PublishedMesh>,
) -> ElementMeta {
    let part_of = prim
        .relationships
        .iter()
        .find(|r| r.name == "bim:partOf")
        .and_then(|r| match r.targets.as_slice() {
            [target] => by_path.get(target.as_str()).copied(),
            _ => None,
        });
    let class = match property(prim, "steel:class") {
        Some(Value::Int(value)) => i32::try_from(*value).ok(),
        None if matches!(
            kind,
            "plate" | "beam" | "column" | "lofted_plate" | "part_instance"
        ) =>
        {
            Some(0)
        }
        _ => None,
    };
    ElementMeta {
        kind: kind.to_owned(),
        name: property(prim, "bim:name").and_then(text).map(str::to_owned),
        schema_version: property(prim, "bim:schemaVersion")
            .and_then(text)
            .map(str::to_owned),
        geometry_mode: property(prim, "bim:geometryMode")
            .and_then(text)
            .map(str::to_owned),
        deactivated: !prim.active
            || property(prim, "bim:isDeactivated") == Some(&Value::Bool(true)),
        placement: placement_read(prim),
        part_of,
        class,
        mesh,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Decoded {
    pub(crate) hole_history:
        BTreeMap<ElementId, beamcraft_layer_engine::authored::cut_history::HoleHistory>,
    pub(crate) member_hole_history:
        BTreeMap<ElementId, beamcraft_layer_engine::authored::cut_history::HoleHistory>,
    pub(crate) cut_history:
        BTreeMap<ElementId, beamcraft_layer_engine::authored::cut_history::CutHistory>,
    pub(crate) plates: Vec<(AuthoredPlate, Option<DerivedMesh>)>,
    pub(crate) members: Vec<(AuthoredMember, Option<DerivedMesh>)>,
    /// Committed lofted plates (A11), decoded but not re-evaluated by the plate verifier:
    /// their quantities were checked at creation and are read from the derived layer.
    pub(crate) lofted: Vec<(
        steel::engine::loft_plate::AuthoredLoftedPlate,
        Option<DerivedMesh>,
    )>,
    /// The scene elements of the committed A14.3 bolt groups (issue 512): each group's
    /// fasteners merged into one world-space mesh at the identity pose. An A05 bolt row and a
    /// weld carry no geometry this version draws.
    pub(crate) bolt_scene: Vec<beamcraft_engine::scene::SceneElement>,
    other_elements: usize,
    pub(crate) definitions: BTreeMap<ContentDigest, DefinitionRecord>,
    /// The levels of the model and the level of every plate, beam and column (D2).
    pub(crate) levels: Levels,
    pub(crate) instances: steel::engine::instance::InstanceGraph,
    pub(crate) grids: Vec<beamcraft_model::grid::Grid>,
    /// T02: validated construction objects, without engineering bodies.
    pub(crate) constructions: Vec<beamcraft_model::construction::ConstructionObject>,
    /// D06: validated annotations bound to features, without engineering bodies.
    pub(crate) annotations: Vec<beamcraft_model::annotation::Annotation>,
    /// The common facts of every element except levels, by id.
    pub(crate) elements: BTreeMap<ElementId, ElementMeta>,
    /// Any geometry subtree or derived-value opinion, including malformed/non-mesh prims.
    pub(crate) derived_elements: BTreeSet<ElementId>,
    /// Display conversion must not reject otherwise valid R01 attachment or inspection.
    reference_scene: Result<Vec<beamcraft_engine::SceneElement>, Refusal>,
}

pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Int(n) => Some(*n),
        Value::Uint(n) => i64::try_from(*n).ok(),
        _ => None,
    }
}

pub(crate) fn numbers<const N: usize>(value: &Value) -> Option<[f64; N]> {
    let Value::Array(items) = value else {
        return None;
    };
    let parsed: Vec<f64> = items.iter().map(number).collect::<Option<_>>()?;
    parsed.try_into().ok()
}

pub(crate) fn text(value: &Value) -> Option<&str> {
    match value {
        Value::Text(t) => Some(t),
        _ => None,
    }
}

pub(crate) fn property<'a>(prim: &'a Prim, name: &str) -> Option<&'a Value> {
    prim.properties
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| p.value.as_ref())
}

/// The through-hole operation records of a committed plate (A04): all four attributes or
/// neither, aligned with each other and cut by the vertex counts, every ordinal strictly
/// increasing and every id a full UUIDv7. A damaged or half-authored record is an integrity
/// error, never a default.
fn decode_hole_records(prim: &Prim) -> Result<Vec<HoleRecord>, Refusal> {
    let bad = || integrity("committed plate has inconsistent hole record attributes");
    let declared = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let names = [
        "steel:hole:pointsMm",
        "steel:hole:vertexCounts",
        "steel:hole:operationIds",
        "steel:hole:ordinals",
        "steel:hole:kinds",
        "steel:hole:generatedBy",
    ];
    let declared: Vec<bool> = names.iter().map(|name| declared(name)).collect();
    if declared.iter().all(|seen| !seen) {
        return Ok(Vec::new());
    }
    if !declared.iter().all(|seen| *seen) {
        return Err(bad());
    }
    let polygons = decode_polygons(
        prim,
        "steel:hole:pointsMm",
        "steel:hole:vertexCounts",
        steel::model::command::MAX_HOLES,
        "committed plate has inconsistent hole record attributes",
    )?;
    let ids = property(prim, "steel:hole:operationIds")
        .and_then(|value| match value {
            Value::Array(items) => items
                .iter()
                .map(|v| text(v).map(str::to_owned))
                .collect::<Option<Vec<_>>>(),
            _ => None,
        })
        .ok_or_else(bad)?;
    let ordinals = property(prim, "steel:hole:ordinals")
        .and_then(|value| match value {
            Value::Array(items) => items
                .iter()
                .map(|v| integer(v).map(|n| usize::try_from(n).ok()))
                .collect::<Option<Vec<_>>>(),
            _ => None,
        })
        .ok_or_else(bad)?;
    let kinds = property(prim, "steel:hole:kinds")
        .and_then(|value| match value {
            Value::Array(items) => items
                .iter()
                .map(|v| text(v).and_then(HoleKind::parse))
                .collect::<Option<Vec<_>>>(),
            _ => None,
        })
        .ok_or_else(bad)?;
    // The generating bolt group of each record (A14.4); the empty string is a hand-placed one.
    let owners = property(prim, "steel:hole:generatedBy")
        .and_then(|value| match value {
            Value::Array(items) => items
                .iter()
                .map(|v| text(v).map(str::to_owned))
                .collect::<Option<Vec<_>>>(),
            _ => None,
        })
        .ok_or_else(bad)?;
    // The prism axis of each record (A13, epic #556 slice 2): the vertical kinds store the
    // unit +Z, a part cut stores its leaning unit axis with a positive Z part.
    let axes = property(prim, "steel:hole:axisDirections")
        .and_then(|value| match value {
            Value::Array(items) => items.iter().map(numbers::<3>).collect::<Option<Vec<_>>>(),
            _ => None,
        })
        .ok_or_else(bad)?;
    if polygons.len() != ids.len()
        || polygons.len() != ordinals.len()
        || polygons.len() != kinds.len()
        || polygons.len() != axes.len()
        || polygons.len() != owners.len()
    {
        return Err(bad());
    }
    let records = polygons
        .into_iter()
        .zip(ids)
        .zip(ordinals)
        .zip(kinds)
        .zip(axes)
        .zip(owners)
        .map(|(((((polygon_mm, id), ordinal), kind), axis), owner)| {
            Ok(HoleRecord {
                operation_id: OpId::parse(&id).map_err(|_| bad())?,
                ordinal: ordinal.ok_or_else(bad)?,
                polygon_mm,
                kind,
                axis_direction_mm: axis,
                owner: match owner.as_str() {
                    "" => None,
                    text => Some(ElementId::parse(text).map_err(|_| bad())?),
                },
            })
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    if records
        .iter()
        .zip(records.iter().skip(1))
        .any(|(a, b)| a.ordinal >= b.ordinal)
    {
        return Err(bad());
    }
    Ok(records)
}

/// The authored thickness side (A12.1); absence is the `top` default, so every plate authored
/// before the field existed reads as `top`. A malformed opinion is an integrity error, never a
/// default.
fn decode_thickness_side(prim: &Prim) -> Result<Option<PlateSide>, Refusal> {
    let Some(property) = prim
        .properties
        .iter()
        .find(|p| p.name == "steel:plate:thicknessSide")
    else {
        return Ok(None);
    };
    if property.type_name != "token" {
        return Err(integrity("thickness side must have USD type token"));
    }
    match &property.value {
        Some(Value::Text(token)) => PlateSide::parse(token)
            .map(Some)
            .ok_or_else(|| integrity("thickness side is not top, middle or bottom")),
        _ => Err(integrity("thickness side must be a token")),
    }
}

/// The P14 position of a member's section about the axis: all six attributes or none; absence is
/// the centred default, so every member authored before the field existed reads as centred and
/// unshifted. A partial set or a malformed opinion is an integrity error, never a default.
fn decode_section_placement(prim: &Prim) -> Result<Option<SectionPlacement>, Refusal> {
    let partial = || integrity("member section placement attributes are all six or none");
    let typed = |name: &str, ty: &str| {
        prim.properties
            .iter()
            .find(|p| p.name == name)
            .map(|p| (p, ty == p.type_name))
    };
    let names = [
        "steel:member:planePosition",
        "steel:member:planeOffsetMm",
        "steel:member:depthPosition",
        "steel:member:depthOffsetMm",
        "steel:member:startOffsetMm",
        "steel:member:endOffsetMm",
    ];
    let present: Vec<_> = names.iter().filter(|n| typed(n, "").is_some()).collect();
    if present.is_empty() {
        return Ok(None);
    }
    if present.len() != names.len() {
        return Err(partial());
    }
    let token_of = |name: &str| {
        let (property, ok) = typed(name, "token").ok_or_else(partial)?;
        if !ok {
            return Err(integrity(
                "member section position must have USD type token",
            ));
        }
        property
            .value
            .as_ref()
            .and_then(text)
            .ok_or_else(|| integrity("member section position is not a token"))
    };
    let offset_of = |name: &str| {
        let (property, ok) = typed(name, "double").ok_or_else(partial)?;
        if !ok {
            return Err(integrity("member section offset must have USD type double"));
        }
        property
            .value
            .as_ref()
            .and_then(number)
            .ok_or_else(|| integrity("member section offset is not a double"))
    };
    let plane = SectionPlanePosition::parse(token_of(names[0])?)
        .ok_or_else(|| integrity("member plane position is not left, centre or right"))?;
    let depth = SectionDepthPosition::parse(token_of(names[2])?)
        .ok_or_else(|| integrity("member depth position is not front, centre or back"))?;
    Ok(Some(SectionPlacement {
        plane,
        plane_offset_mm: offset_of(names[1])?,
        depth,
        depth_offset_mm: offset_of(names[3])?,
        start_offset_mm: offset_of(names[4])?,
        end_offset_mm: offset_of(names[5])?,
    }))
}

fn decode_plate(prim: &Prim, id: ElementId) -> Result<AuthoredPlate, Refusal> {
    let bad = || integrity("committed plate lacks a required authored input");
    let name = property(prim, "bim:name").and_then(text).ok_or_else(bad)?;
    let thickness = property(prim, "steel:plate:thicknessMm")
        .and_then(number)
        .ok_or_else(bad)?;
    let Some(Value::Array(points)) = property(prim, "steel:plate:contourPointsMm") else {
        return Err(bad());
    };
    let contour = points
        .iter()
        .map(numbers::<3>)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(bad)?;
    let translation = property(prim, "xformOp:translate")
        .and_then(numbers::<3>)
        .ok_or_else(bad)?;
    let [w, x, y, z] = property(prim, "xformOp:orient")
        .and_then(numbers::<4>)
        .ok_or_else(bad)?;
    let material = decode_material(prim)?;
    Ok(AuthoredPlate {
        id,
        name: name.to_owned(),
        class: decode_class(prim)?,
        contour_points_mm: contour,
        thickness_mm: thickness,
        thickness_side: decode_thickness_side(prim)?,
        corners: steel::layer::decode_plate_corners(prim)
            .map_err(|_| integrity("invalid authored plate corners"))?,
        placement: beamcraft_model::command::Placement {
            translation_mm: translation,
            orientation_xyzw: [x, y, z, w],
        },
        material,
        holes_mm: decode_holes(prim)?,
        cuts: decode_cut(prim)?,
        hole_records: decode_hole_records(prim)?,
        bends: decode_bends(prim)?,
    })
}

/// A committed lofted plate's authored inputs (A11): the two face contours as authored. The
/// three loft attributes appear together; a half-authored or malformed record is an integrity
/// error, never a default. The stored form token is checked by the caller.
fn decode_lofted(
    prim: &Prim,
    id: ElementId,
) -> Result<steel::engine::loft_plate::AuthoredLoftedPlate, Refusal> {
    let bad = || integrity("committed lofted plate lacks a required authored input");
    let contour = |name: &str| -> Result<Vec<[f64; 3]>, Refusal> {
        let Some(Value::Array(points)) = property(prim, name) else {
            return Err(bad());
        };
        points
            .iter()
            .map(numbers::<3>)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(bad)
    };
    let start = contour("steel:plate:loftStartMm")?;
    let end = contour("steel:plate:loftEndMm")?;
    let translation = property(prim, "xformOp:translate")
        .and_then(numbers::<3>)
        .ok_or_else(bad)?;
    let [w, x, y, z] = property(prim, "xformOp:orient")
        .and_then(numbers::<4>)
        .ok_or_else(bad)?;
    Ok(steel::engine::loft_plate::AuthoredLoftedPlate {
        id,
        name: property(prim, "bim:name")
            .and_then(text)
            .ok_or_else(bad)?
            .to_owned(),
        class: decode_class(prim)?,
        start_points_mm: start,
        end_points_mm: end,
        placement: beamcraft_model::command::Placement {
            translation_mm: translation,
            orientation_xyzw: [x, y, z, w],
        },
        material: decode_material(prim)?,
    })
}

/// The authored int32 part class; absence defaults to zero, malformed opinions are refused.
pub(crate) fn decode_class(prim: &Prim) -> Result<i32, Refusal> {
    let Some(property) = prim.properties.iter().find(|p| p.name == "steel:class") else {
        return Ok(0);
    };
    if property.type_name != "int" {
        return Err(integrity("part class must have USD type int"));
    }
    match property.value {
        Some(Value::Int(value)) => {
            i32::try_from(value).map_err(|_| integrity("part class exceeds int32"))
        }
        _ => Err(integrity("part class must be an integer")),
    }
}

/// The owned plane-cut records of a committed element (A03, amendment A-2): five parallel
/// attributes, all five or none, of one common length. A damaged or half-authored list is an
/// integrity error, never a default; the engine re-admits every record on replay.
fn decode_cut(prim: &Prim) -> Result<Vec<CutRecord>, Refusal> {
    const FIELDS: [&str; 5] = [
        "steel:cut:operationId",
        "steel:cut:ordinal",
        "steel:cut:pointMm",
        "steel:cut:normal",
        "steel:cut:keep",
    ];
    let bad = || integrity("committed element has inconsistent cut attributes");
    let declared = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let count = FIELDS.iter().filter(|name| declared(name)).count();
    if count == 0 {
        return Ok(Vec::new());
    }
    if count != FIELDS.len() {
        return Err(bad());
    }
    let strings = |name: &str| -> Result<Vec<String>, Refusal> {
        match property(prim, name) {
            Some(Value::Array(values)) => values
                .iter()
                .map(|v| text(v).map(|s| s.to_owned()).ok_or_else(bad))
                .collect(),
            _ => Err(bad()),
        }
    };
    let ids = strings(FIELDS[0])?;
    let ordinals: Vec<u16> = match property(prim, FIELDS[1]) {
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| u16::try_from(integer(v).ok_or_else(bad)?).map_err(|_| bad()))
            .collect::<Result<_, _>>()?,
        _ => return Err(bad()),
    };
    let mut points = Vec::new();
    let mut normals = Vec::new();
    match property(prim, FIELDS[2]) {
        Some(Value::Array(values)) => {
            for v in values {
                points.push(numbers::<3>(v).ok_or_else(bad)?);
            }
        }
        _ => return Err(bad()),
    }
    match property(prim, FIELDS[3]) {
        Some(Value::Array(values)) => {
            for v in values {
                normals.push(numbers::<3>(v).ok_or_else(bad)?);
            }
        }
        _ => return Err(bad()),
    }
    let keeps: Vec<KeepSide> = match property(prim, FIELDS[4]) {
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| KeepSide::parse(text(v).ok_or_else(bad)?).ok_or_else(bad))
            .collect::<Result<_, _>>()?,
        _ => return Err(bad()),
    };
    if ids.len() != ordinals.len()
        || points.len() != ordinals.len()
        || normals.len() != ordinals.len()
        || keeps.len() != ordinals.len()
    {
        return Err(bad());
    }
    ids.iter()
        .zip(
            ordinals
                .iter()
                .zip(points.iter().zip(normals.iter().zip(keeps.iter()))),
        )
        .map(|(id, (ordinal, (point, (normal, keep))))| {
            Ok(CutRecord {
                operation_id: OpId::parse(id).map_err(|_| bad())?,
                ordinal: *ordinal,
                point_mm: *point,
                normal: *normal,
                keep: *keep,
            })
        })
        .collect()
}

/// The member-hole operation records of a committed member (A04.2): all eleven attributes or
/// none, aligned with each other, the polygons cut by the vertex counts, every ordinal strictly
/// increasing and every id a full UUIDv7. A damaged or half-authored record is an integrity
/// error, never a default.
fn decode_member_hole_records(prim: &Prim) -> Result<Vec<MemberHoleRecord>, Refusal> {
    const FIELDS: [&str; 11] = [
        "steel:mhole:pointsMm",
        "steel:mhole:vertexCounts",
        "steel:mhole:operationIds",
        "steel:mhole:ordinals",
        "steel:mhole:kinds",
        "steel:mhole:axisPointsMm",
        "steel:mhole:axisDirections",
        "steel:mhole:extents",
        "steel:mhole:extentFromMm",
        "steel:mhole:extentToMm",
        "steel:mhole:generatedBy",
    ];
    let bad = || integrity("committed member has inconsistent hole record attributes");
    let declared = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let count = FIELDS.iter().filter(|name| declared(name)).count();
    if count == 0 {
        return Ok(Vec::new());
    }
    if count != FIELDS.len() {
        return Err(bad());
    }
    let polygons = decode_polygons(
        prim,
        FIELDS[0],
        FIELDS[1],
        steel::model::command::MAX_HOLES,
        "committed member has inconsistent hole record attributes",
    )?;
    let ids: Vec<String> = match property(prim, FIELDS[2]) {
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| text(v).map(str::to_owned).ok_or_else(bad))
            .collect::<Result<_, _>>()?,
        _ => return Err(bad()),
    };
    let ordinals: Vec<usize> = match property(prim, FIELDS[3]) {
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| usize::try_from(integer(v).ok_or_else(bad)?).map_err(|_| bad()))
            .collect::<Result<_, _>>()?,
        _ => return Err(bad()),
    };
    let kinds: Vec<steel::model::command::MemberHoleKind> = match property(prim, FIELDS[4]) {
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| {
                steel::model::command::MemberHoleKind::parse(text(v).ok_or_else(bad)?)
                    .ok_or_else(bad)
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(bad()),
    };
    let mut axis_points = Vec::new();
    let mut directions = Vec::new();
    for (field, sink) in [(FIELDS[5], &mut axis_points), (FIELDS[6], &mut directions)] {
        match property(prim, field) {
            Some(Value::Array(values)) => {
                for v in values.iter() {
                    sink.push(numbers::<3>(v).ok_or_else(bad)?);
                }
            }
            _ => return Err(bad()),
        }
    }
    let doubles = |field: &str| -> Result<Vec<f64>, Refusal> {
        match property(prim, field) {
            Some(Value::Array(values)) => {
                values.iter().map(|v| number(v).ok_or_else(bad)).collect()
            }
            _ => Err(bad()),
        }
    };
    let extents: Vec<HoleExtent> = match property(prim, FIELDS[7]) {
        Some(Value::Array(values)) => {
            let from = doubles(FIELDS[8])?;
            let to = doubles(FIELDS[9])?;
            values
                .iter()
                .zip(from)
                .zip(to)
                .map(|((v, start), end)| {
                    HoleExtent::parse(text(v).ok_or_else(bad)?, start, end).ok_or_else(bad)
                })
                .collect::<Result<Vec<_>, _>>()?
        }
        _ => return Err(bad()),
    };
    if polygons.len() != ids.len()
        || polygons.len() != ordinals.len()
        || polygons.len() != axis_points.len()
        || polygons.len() != directions.len()
        || polygons.len() != extents.len()
    {
        return Err(bad());
    }
    // The generating bolt group of each record (the F06 member-hole amendment); the empty
    // string is a hand-placed one.
    let owners: Vec<String> = match property(prim, FIELDS[10]) {
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| text(v).map(str::to_owned).ok_or_else(bad))
            .collect::<Result<_, _>>()?,
        _ => return Err(bad()),
    };
    if polygons.len() != owners.len() || polygons.len() != kinds.len() {
        return Err(bad());
    }
    polygons
        .into_iter()
        .zip(ids)
        .zip(ordinals)
        .zip(axis_points)
        .zip(directions)
        .zip(extents)
        .zip(owners)
        .zip(kinds)
        .map(
            |(
                ((((((polygon_mm, id), ordinal), axis_point_mm), axis_direction), extent), owner),
                kind,
            )| {
                Ok(MemberHoleRecord {
                    operation_id: OpId::parse(&id).map_err(|_| bad())?,
                    ordinal,
                    kind,
                    axis_point_mm,
                    axis_direction,
                    extent,
                    polygon_mm,
                    owner: match owner.as_str() {
                        "" => None,
                        text => Some(ElementId::parse(text).map_err(|_| bad())?),
                    },
                })
            },
        )
        .collect()
}

/// The through-hole polygons of a committed plate: the flat point array cut by the vertex counts.
/// Both attributes or neither; every count is at least three and every `z` is zero.
fn decode_holes(prim: &Prim) -> Result<Vec<Vec<[f64; 2]>>, Refusal> {
    decode_polygons(
        prim,
        "steel:plate:holePointsMm",
        "steel:plate:holeVertexCounts",
        steel::model::command::MAX_HOLES,
        "committed plate has inconsistent hole attributes",
    )
}

/// The owned bend records of a committed plate (A10, amendment A-2): seven parallel attributes,
/// all seven or none, of one common length. A damaged or half-authored list is an integrity
/// error, never a default; the engine re-admits every record on replay. A fold stores its
/// radius twice and a zero angle in the second-radius and angle slots; a roll stores a zero
/// angle and, for a cylinder, its one radius twice.
fn decode_bends(prim: &Prim) -> Result<Vec<BendRecord>, Refusal> {
    const FIELDS: [&str; 7] = [
        "steel:plate:bendOperationId",
        "steel:plate:bendKind",
        "steel:plate:bendLineAMm",
        "steel:plate:bendLineBMm",
        "steel:plate:bendRadiusMm",
        "steel:plate:bendRadiusBMm",
        "steel:plate:bendAngleRad",
    ];
    let bad = || integrity("committed plate has inconsistent bend attributes");
    let declared = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let count = FIELDS.iter().filter(|name| declared(name)).count();
    if count == 0 {
        return Ok(Vec::new());
    }
    if count != FIELDS.len() {
        return Err(bad());
    }
    let strings = |name: &str| -> Result<Vec<String>, Refusal> {
        match property(prim, name) {
            Some(Value::Array(values)) => values
                .iter()
                .map(|v| text(v).map(|s| s.to_owned()).ok_or_else(bad))
                .collect(),
            _ => Err(bad()),
        }
    };
    let ids = strings(FIELDS[0])?;
    let kinds: Vec<&str> = match property(prim, FIELDS[1]) {
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| text(v).ok_or_else(bad))
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(bad()),
    };
    let read_points = |name: &str| -> Result<Vec<[f64; 3]>, Refusal> {
        match property(prim, name) {
            Some(Value::Array(values)) => values
                .iter()
                .map(|v| numbers::<3>(v).ok_or_else(bad))
                .collect(),
            _ => Err(bad()),
        }
    };
    let lines_a = read_points(FIELDS[2])?;
    let lines_b = read_points(FIELDS[3])?;
    let doubles = |name: &str| -> Result<Vec<f64>, Refusal> {
        match property(prim, name) {
            Some(Value::Array(values)) => {
                values.iter().map(|v| number(v).ok_or_else(bad)).collect()
            }
            _ => Err(bad()),
        }
    };
    let radii = doubles(FIELDS[4])?;
    let radii_b = doubles(FIELDS[5])?;
    let angles = doubles(FIELDS[6])?;
    let n = ids.len();
    if kinds.len() != n
        || lines_a.len() != n
        || lines_b.len() != n
        || radii.len() != n
        || radii_b.len() != n
        || angles.len() != n
        || n > MAX_BENDS
    {
        return Err(bad());
    }
    ids.iter()
        .zip(kinds.iter())
        .enumerate()
        .map(|(i, (id, kind))| {
            let get = |values: &Vec<[f64; 3]>, index: usize| -> Result<[f64; 3], Refusal> {
                values.get(index).copied().ok_or_else(bad)
            };
            let (a, b) = (get(&lines_a, i)?, get(&lines_b, i)?);
            let radius = radii.get(i).copied().ok_or_else(bad)?;
            let radius_b = radii_b.get(i).copied().ok_or_else(bad)?;
            let angle = angles.get(i).copied().ok_or_else(bad)?;
            let spec = match *kind {
                "fold" => BendSpec::Fold {
                    a_mm: a,
                    b_mm: b,
                    radius_mm: radius,
                    angle_rad: angle,
                },
                "roll" => BendSpec::Roll {
                    a_mm: a,
                    b_mm: b,
                    radius_mm: radius,
                    radius_b_mm: if radius_b == radius {
                        None
                    } else {
                        Some(radius_b)
                    },
                },
                _ => return Err(bad()),
            };
            Ok(BendRecord {
                operation_id: OpId::parse(id).map_err(|_| bad())?,
                spec,
            })
        })
        .collect()
}

/// Planar polygons stored as one flat `double3[]` point array cut by an `int[]` of vertex counts:
/// both attributes or neither (none is an empty list); every `z` is zero and the counts add up to
/// the points. `max_groups` only bounds the up-front allocation.
pub(crate) fn decode_polygons(
    prim: &Prim,
    points_name: &str,
    counts_name: &str,
    max_groups: usize,
    message: &'static str,
) -> Result<Vec<Vec<[f64; 2]>>, Refusal> {
    let bad = || integrity(message);
    // A declaration without a value is not "no polygons": it is a damaged record.
    let declared = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let (points, counts) = match (property(prim, points_name), property(prim, counts_name)) {
        (None, None) if !declared(points_name) && !declared(counts_name) => {
            return Ok(Vec::new());
        }
        (Some(Value::Array(points)), Some(Value::Array(counts))) => (points, counts),
        _ => return Err(bad()),
    };
    let points: Vec<[f64; 3]> = points
        .iter()
        .map(numbers::<3>)
        .collect::<Option<_>>()
        .ok_or_else(bad)?;
    let mut groups = Vec::with_capacity(counts.len().min(max_groups));
    let mut at = 0usize;
    for count in counts {
        let n = usize::try_from(integer(count).ok_or_else(bad)?).map_err(|_| bad())?;
        let end = at.checked_add(n).ok_or_else(bad)?;
        let group = points.get(at..end).ok_or_else(bad)?;
        if group.iter().any(|p| p[2] != 0.0) {
            return Err(bad());
        }
        groups.push(group.iter().map(|p| [p[0], p[1]]).collect());
        at = end;
    }
    if at != points.len() {
        return Err(bad());
    }
    Ok(groups)
}

/// One planar polygon stored as a `double3[]` with every `z` zero.
pub(crate) fn decode_polygon(
    prim: &Prim,
    name: &str,
    message: &'static str,
) -> Result<Vec<[f64; 2]>, Refusal> {
    let bad = || integrity(message);
    let Some(Value::Array(points)) = property(prim, name) else {
        return Err(bad());
    };
    points
        .iter()
        .map(|p| match numbers::<3>(p) {
            Some([x, y, 0.0]) => Some([x, y]),
            _ => None,
        })
        .collect::<Option<_>>()
        .ok_or_else(bad)
}

/// The one pinned material target of an element: none, or exactly one definition path. An
/// explicit empty target list and an absent relationship both mean the material is unknown.
fn decode_material(prim: &Prim) -> Result<Option<ContentDigest>, Refusal> {
    let Some(relationship) = prim.relationships.iter().find(|r| r.name == "bim:material") else {
        return Ok(None);
    };
    match relationship.targets.as_slice() {
        [] => Ok(None),
        [target] => Ok(Some(definition_digest(target).ok_or_else(|| {
            integrity("material target is not an immutable definition")
        })?)),
        _ => Err(integrity("plate has more than one material target")),
    }
}

fn decode_mesh(prim: &Prim) -> Option<DerivedMesh> {
    let Value::Array(points) = property(prim, "points")? else {
        return None;
    };
    let Value::Array(counts) = property(prim, "faceVertexCounts")? else {
        return None;
    };
    let Value::Array(indices) = property(prim, "faceVertexIndices")? else {
        return None;
    };
    let points = points
        .iter()
        .map(|p| {
            let [x, y, z] = numbers::<3>(p)?;
            Some([x as f32, y as f32, z as f32])
        })
        .collect::<Option<Vec<_>>>()?;
    Some(DerivedMesh {
        points,
        counts: counts.iter().map(integer).collect::<Option<_>>()?,
        indices: indices.iter().map(integer).collect::<Option<_>>()?,
        shape_key: property(prim, "bim:shapeKey").and_then(text)?.to_owned(),
        orientation: property(prim, "orientation").and_then(text)?.to_owned(),
        subdivision: property(prim, "subdivisionScheme")
            .and_then(text)?
            .to_owned(),
        stored: decode_stored(prim)?,
    })
}

/// The quantity record stored beside a mesh: absent (`Some(None)`), complete (`Some(Some(..))`)
/// or malformed (`None`). A record is absent only when none of its attributes exist; otherwise
/// every field must be there with its USD type, and a mass value only with a `current` mass.
fn decode_stored(prim: &Prim) -> Option<Option<StoredRecord>> {
    let typed = |name: &str, ty: &str| -> Option<Option<&Value>> {
        let Some(p) = prim.properties.iter().find(|p| p.name == name) else {
            return Some(None);
        };
        match &p.value {
            Some(v) if p.type_name == ty && !matches!(v, Value::Block) => Some(Some(v)),
            _ => None,
        }
    };
    // Absent only when no attribute of the record exists; a partial record is damaged, so
    // removing the signature cannot make a tampered value look like a missing record.
    const FIELDS: [&str; 7] = [
        "bim:volumeMm3",
        "bim:volumeStatus",
        "bim:massKg",
        "bim:massStatus",
        "bim:shapeSignature",
        "bim:massSignature",
        "bim:quantityAlgorithm",
    ];
    if !prim
        .properties
        .iter()
        .any(|p| FIELDS.contains(&p.name.as_str()))
    {
        return Some(None);
    }
    let string = |name: &str, ty: &str| -> Option<&str> { text(typed(name, ty)??) };
    let digest = |name: &str| -> Option<ContentDigest> {
        string(name, "string")?.parse::<ContentDigest>().ok()
    };
    let mass_kg = match typed("bim:massKg", "double")? {
        None => None,
        Some(value) => Some(number(value)?),
    };
    let record = StoredRecord {
        volume_mm3: number(typed("bim:volumeMm3", "double")??)?,
        volume_status: string("bim:volumeStatus", "token")?.to_owned(),
        mass_kg,
        mass_status: string("bim:massStatus", "token")?.to_owned(),
        shape_signature: digest("bim:shapeSignature")?,
        mass_signature: digest("bim:massSignature")?,
        algorithm: string("bim:quantityAlgorithm", "string")?.to_owned(),
    };
    Some(Some(record))
}

/// Reads every prim of the pinned stage and decodes the plates and their derived meshes.
pub(crate) fn decode(
    reader: &Reader,
    opened: &Opened,
    control: &Control,
) -> Result<Decoded, Refusal> {
    decode_observing(reader, opened, control, |_| {})
}

fn decode_observing(
    reader: &Reader,
    opened: &Opened,
    control: &Control,
    observe: impl FnOnce(&[Prim]),
) -> Result<Decoded, Refusal> {
    let mut prims = Vec::new();
    let mut cursor = None;
    loop {
        let page = reader.read(&opened.context, cursor.as_ref(), control)?;
        prims.extend(page.items);
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    let links = steel::layer::links(&prims)?;
    let parts = prims
        .iter()
        .filter_map(|p| {
            if p.sources.is_empty()
                || p.sources.iter().any(|s| !s.owned)
                || property(p, "bim:schemaVersion").and_then(text) != Some("0.1.0")
                || property(p, "bim:geometryMode").and_then(text) != Some("parametric")
            {
                return None;
            }
            Some((
                ElementId::parse(p.element_id.as_deref()?).ok()?,
                steel::model::instance::PartKind::parse(
                    property(p, "bim:elementKind").and_then(text)?,
                )?,
            ))
        })
        .collect();
    let instances = steel::engine::instance::InstanceGraph::build(parts, &links)?;
    let prims = beamcraft_layer_engine::authored::instance::resolve(prims)?;
    let by_path: BTreeMap<&str, &Prim> = prims.iter().map(|p| (p.path.as_str(), p)).collect();
    let mut plates = Vec::new();
    let mut members = Vec::new();
    let mut lofted = Vec::new();
    let mut bolt_views = Vec::new();
    let mut other = 0usize;
    let mut elements = BTreeMap::new();
    let ids: BTreeMap<&str, ElementId> = prims
        .iter()
        .filter_map(|p| {
            Some((
                p.path.as_str(),
                ElementId::parse(p.element_id.as_deref()?).ok()?,
            ))
        })
        .collect();
    for prim in &prims {
        let Some(text_id) = prim.element_id.as_deref() else {
            continue;
        };
        let id = ElementId::parse(text_id).map_err(|_| integrity("element id is not a UUIDv7"))?;
        let category = property(prim, "bim:elementKind")
            .and_then(text)
            .and_then(beamcraft_model::prim::ElementCategory::from_kind)
            .ok_or_else(|| integrity("unknown element category"))?;
        if prim.path != id.prim_path(category) {
            return Err(integrity("element path does not match its id"));
        }
        let mesh = || {
            by_path
                .get(format!("{}/Geometry", prim.path).as_str())
                .and_then(|m| decode_mesh(m))
        };
        let kind = property(prim, "bim:elementKind").and_then(text);
        if kind != Some("level") {
            let proxy_mesh = match kind {
                Some("plate" | "beam" | "column") => None,
                _ => mesh().as_ref().and_then(published_mesh),
            };
            elements.insert(
                id,
                element_meta(prim, kind.unwrap_or("unknown"), &ids, proxy_mesh),
            );
        }
        match kind {
            Some("plate")
                if property(prim, "steel:plate:form").and_then(text) == Some("lofted") =>
            {
                lofted.push((decode_lofted(prim, id)?, mesh()))
            }
            Some("plate") => plates.push((decode_plate(prim, id)?, mesh())),
            Some("beam") => members.push((decode_member(prim, id, MemberKind::Beam)?, mesh())),
            Some("column") => {
                members.push((decode_member(prim, id, MemberKind::Column)?, mesh()));
            }
            // The read-only reference representation is decoded separately below.
            Some("reference") => {}
            // An A14.3 group joins the scene with its fasteners (issue 512); its stored record
            // was validated by the layer's structural read, and the fastener definition must
            // resolve below, so an incomplete group refuses the inspection instead of losing
            // its bolts from the picture.
            Some("connection")
                if property(prim, "steel:connection:type").and_then(text) == Some("bolt_group")
                    && property(prim, "steel:bolt:point1Mm").is_some() =>
            {
                other += 1;
                bolt_views.push(crate::bolt::bolt_group_of(prim, id, &ids)?);
            }
            _ => other += 1,
        }
    }
    // T01.8: a bound member's world axis points are derived from its grid's frame and the
    // stored local points at read time, so the grid edit that moved it never wrote the member.
    // A binding without its grid is an integrity error, not a silent unbound member. With the
    // bind-time frame snapshot (issue 569 item 7) the placement is conjugated by the frame
    // delta first: the derived axis then reads back through the moved placement, and the
    // section orientation, roll and element-local cuts and holes follow the axis rigidly.
    if members.iter().any(|(m, _)| m.follow.is_some()) {
        let grids = beamcraft_layer_engine::authored::grid::read_grids(&prims)?;
        for (member, _) in members.iter_mut() {
            if let Some(follow) = &member.follow {
                let frame = grids
                    .iter()
                    .find(|g| g.id == follow.grid)
                    .ok_or_else(|| integrity("a bound member's grid is missing"))?;
                let placed = steel::engine::member::grid_followed_placement(
                    frame,
                    follow,
                    &member.placement,
                )
                .unwrap_or(member.placement);
                let axis =
                    steel::engine::member::grid_world_axis(frame, &placed, &follow.local_axis_mm);
                member.placement = placed;
                member.axis_points_mm = axis;
            }
        }
    }
    let definitions = decode_definitions(&prims)?;
    let levels = levels_of(&prims)?;
    let derived_elements = plates
        .iter()
        .map(|(p, _)| &p.id)
        .chain(lofted.iter().map(|(p, _)| &p.id))
        .filter_map(|id| {
            let path = id.prim_path(beamcraft_model::prim::ElementCategory::Part);
            let geometry = format!("{path}/Geometry");
            let prefix = format!("{path}/");
            let has_geometry = by_path
                .range(path.as_str()..)
                .take_while(|(p, _)| **p == path || p.starts_with(&prefix))
                .any(|(_, p)| {
                    p.path == geometry
                        || p.path.starts_with(&format!("{geometry}/"))
                        || p.type_name.as_deref() == Some("Mesh")
                        || p.properties.iter().any(|v| {
                            ["bim:shape", "bim:volume", "bim:mass", "bim:quantity"]
                                .iter()
                                .any(|prefix| v.name.starts_with(prefix))
                        })
                });
            has_geometry.then_some(*id)
        })
        .collect();
    let cut_history = prims
        .iter()
        .filter_map(|p| {
            p.element_id
                .as_deref()
                .and_then(|s| ElementId::parse(s).ok())
                .map(|id| (id, p))
        })
        .filter(|(_, p)| {
            !p.sources.is_empty()
                && p.sources.iter().all(|s| s.owned)
                && property(p, "bim:schemaVersion").and_then(text) == Some("0.1.0")
                && property(p, "bim:geometryMode").and_then(text) == Some("parametric")
                && matches!(
                    property(p, "bim:elementKind").and_then(text),
                    Some("plate" | "beam" | "column")
                )
        })
        .map(|(id, p)| Ok((id, beamcraft_layer_engine::authored::cut_history::read(p)?)))
        .collect::<Result<BTreeMap<_, _>, Refusal>>()?;
    let hole_history = prims
        .iter()
        .filter_map(|p| {
            p.element_id
                .as_deref()
                .and_then(|id| ElementId::parse(id).ok())
                .map(|id| (id, p))
        })
        .filter(|(id, _)| cut_history.contains_key(id))
        .map(|(id, p)| {
            Ok((
                id,
                beamcraft_layer_engine::authored::cut_history::read_holes(p)?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>, Refusal>>()?;
    let member_hole_history = prims
        .iter()
        .filter_map(|p| {
            p.element_id
                .as_deref()
                .and_then(|id| ElementId::parse(id).ok())
                .map(|id| (id, p))
        })
        .filter(|(id, _)| cut_history.contains_key(id))
        .map(|(id, p)| {
            Ok((
                id,
                beamcraft_layer_engine::authored::cut_history::read_member_holes(p)?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>, Refusal>>()?;
    let mut decoded = Decoded {
        hole_history,
        member_hole_history,
        cut_history,
        plates,
        members,
        lofted,
        bolt_scene: Vec::new(),
        other_elements: other,
        definitions,
        levels,
        instances,
        grids: beamcraft_layer_engine::authored::grid::read_grids(&prims)?,
        constructions: beamcraft_layer_engine::authored::construction::read_constructions(&prims)?,
        annotations: beamcraft_layer_engine::authored::annotation::read_annotations(&prims)?,
        elements,
        derived_elements,
        reference_scene: crate::reference_view::scene_elements(&prims),
    };
    // The bolt groups are drawn once the parts they clamp are decoded: each fastener's nut
    // stack seats on the far face of its joint (issue 562 item 5).
    crate::bolt::attach_bolt_scene(&mut decoded, bolt_views)?;
    observe(&prims);
    Ok(decoded)
}

/// A committed member's authored inputs. The profile is one required pinned definition target;
/// an absent or empty profile relationship is an integrity error, never a default.
fn decode_member(prim: &Prim, id: ElementId, kind: MemberKind) -> Result<AuthoredMember, Refusal> {
    let bad = || integrity("committed member lacks a required authored input");
    let name = property(prim, "bim:name").and_then(text).ok_or_else(bad)?;
    // T01.8: a bound member stores its grid-local axis points and no world axis points; the
    // caller derives the world geometry from the grid frame. An unbound member stores the
    // world points. Either storage admits exactly one truth.
    let follow = match prim
        .relationships
        .iter()
        .find(|r| r.name == "bim:followsGrid")
    {
        None => None,
        Some(r) => match r.targets.as_slice() {
            [] => None,
            [target] => {
                // The target prim path ends `GRD_<32 hex digits>`; the digits are the GridId.
                let hex = || -> Option<&str> {
                    let name = target.rsplit('/').next()?;
                    let (_, hex) = name.split_once('_')?;
                    (hex.len() == 32).then_some(hex)
                }()
                .ok_or_else(|| integrity("a binding target is not a grid element"))?;
                let mut bytes = [0u8; 16];
                for (slot, index) in bytes.iter_mut().zip(0usize..) {
                    *slot =
                        u8::from_str_radix(hex.get(index * 2..index * 2 + 2).ok_or_else(bad)?, 16)
                            .map_err(|_| integrity("a binding target is not a grid element"))?;
                }
                let uuid = beamcraft_model::id::Uuid7::from_bytes(bytes)
                    .map_err(|_| integrity("a binding target is not a grid element"))?;
                let grid = ElementId::from_uuid(uuid);
                let Some(Value::Array(local)) = property(prim, "steel:grid:localAxisMm") else {
                    return Err(bad());
                };
                let local_axis_mm: Vec<[f64; 3]> = local
                    .iter()
                    .map(numbers::<3>)
                    .collect::<Option<_>>()
                    .ok_or_else(bad)?;
                if local_axis_mm.len() < 2 {
                    return Err(bad());
                }
                // The bind-time frame snapshot (issue 569 item 7); absent on records stored
                // before the field existed, which follow the axis points only.
                let frame = match (
                    property(prim, "steel:grid:followOriginMm").and_then(numbers::<3>),
                    property(prim, "steel:grid:followRotationZw").and_then(numbers::<2>),
                ) {
                    (Some([x, y, _]), Some(zw)) => Some(beamcraft_model::grid::GridFrameSnapshot {
                        translation_mm: [x, y],
                        orientation_zw: zw,
                    }),
                    (None, None) => None,
                    _ => return Err(bad()),
                };
                Some(steel::engine::member::GridFollow {
                    grid,
                    local_axis_mm,
                    frame,
                })
            }
            _ => return Err(bad()),
        },
    };
    let axis: Vec<[f64; 3]> = if let Some(follow) = &follow {
        follow.local_axis_mm.clone()
    } else {
        let Some(Value::Array(points)) = property(prim, "bim:axisPointsMm") else {
            return Err(bad());
        };
        let points: Vec<[f64; 3]> = points
            .iter()
            .map(numbers::<3>)
            .collect::<Option<_>>()
            .ok_or_else(bad)?;
        if points.len() < 2 {
            return Err(bad());
        }
        points
    };
    let roll_rad = property(prim, "steel:member:rollRad")
        .map(|v| number(v).ok_or_else(bad))
        .transpose()?;
    let section_placement = decode_section_placement(prim)?;
    let profile = match prim
        .relationships
        .iter()
        .find(|r| r.name == "bim:profile")
        .map(|r| r.targets.as_slice())
    {
        Some([target]) => definition_digest(target)
            .ok_or_else(|| integrity("profile target is not an immutable definition"))?,
        _ => return Err(bad()),
    };
    let translation = property(prim, "xformOp:translate")
        .and_then(numbers::<3>)
        .ok_or_else(bad)?;
    let [w, x, y, z] = property(prim, "xformOp:orient")
        .and_then(numbers::<4>)
        .ok_or_else(bad)?;
    Ok(AuthoredMember {
        curved: match property(prim, "steel:member:pathType") {
            None => false,
            Some(v) if text(v) == Some("arc") => true,
            _ => return Err(bad()),
        },
        id,
        kind,
        name: name.to_owned(),
        class: decode_class(prim)?,
        axis_points_mm: axis,
        follow,
        profile,
        roll_rad,
        section_placement,
        placement: beamcraft_model::command::Placement {
            translation_mm: translation,
            orientation_xyzw: [x, y, z, w],
        },
        material: decode_material(prim)?,
        cuts: decode_cut(prim)?,
        hole_records: decode_member_hole_records(prim)?,
    })
}

pub(crate) fn kernel_mesh(solid: &SolidMesh) -> Result<DerivedMesh, Refusal> {
    let points = solid
        .vertices()
        .iter()
        .map(|p| {
            let cast = [p[0] as f32, p[1] as f32, p[2] as f32];
            if cast.iter().all(|v| v.is_finite()) {
                Ok(cast)
            } else {
                Err(Refusal::new(
                    ErrorCode::UnsupportedGeometry,
                    "mesh coordinate does not fit float32",
                ))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Far from the element origin float32 cannot tell nearby vertices apart; a mesh that loses
    // vertices that way would store a different (even flat) solid than the one measured.
    let distinct = |bits: &mut std::collections::BTreeSet<[u64; 3]>, p: [f64; 3]| {
        bits.insert(p.map(|v| (v + 0.0).to_bits()));
    };
    let (mut exact, mut stored) = (
        std::collections::BTreeSet::new(),
        std::collections::BTreeSet::new(),
    );
    for (p, cast) in solid.vertices().iter().zip(&points) {
        distinct(&mut exact, *p);
        distinct(&mut stored, cast.map(f64::from));
    }
    if exact.len() != stored.len() {
        return Err(Refusal::new(
            ErrorCode::UnsupportedGeometry,
            "mesh coordinates collapse in float32; the element is too far from its origin",
        ));
    }
    Ok(DerivedMesh {
        points,
        counts: vec![3; solid.triangles().len()],
        indices: solid
            .triangles()
            .iter()
            .flatten()
            .map(|i| i64::from(*i))
            .collect(),
        shape_key: solid.digest().to_string(),
        orientation: "rightHanded".into(),
        subdivision: "none".into(),
        stored: None,
    })
}

thread_local! {
    /// The kernel bodies this thread has evaluated, by their exact shape inputs (issue 26): the
    /// head that a command reads and the candidate that its commit verifier re-reads share them,
    /// as do the copies and repeated parts of one model. Bounded by the cache itself.
    static BODIES: RefCell<BodyCache> = const { RefCell::new(BodyCache::new()) };
}

/// Re-evaluates every committed plate and member with the kernel, resolving their pinned
/// definitions from the same stage. A body this thread already evaluated for bit-identical shape
/// inputs is reused; the caller still compares every stored mesh with the body returned here.
pub(crate) fn evaluate_decoded(
    decoded: &Decoded,
) -> Result<(Vec<PlateRecord>, Vec<MemberRecord>), Refusal> {
    let shared = BODIES.try_with(|cache| {
        cache
            .try_borrow_mut()
            .ok()
            .map(|mut cache| evaluate_with(decoded, &mut cache))
    });
    match shared {
        Ok(Some(result)) => result,
        // The thread is ending or the cache is in use further up the stack: evaluate with a
        // cache of this call alone rather than fail.
        Ok(None) | Err(_) => evaluate_with(decoded, &mut BodyCache::new()),
    }
}

/// Hits and misses of this thread's body cache since the thread started: a diagnostic for tests
/// and measurements, never model data. `None` while the cache is in use or the thread is ending.
pub fn body_cache_counts() -> Option<(u64, u64)> {
    BODIES
        .try_with(|cache| {
            cache
                .try_borrow()
                .ok()
                .map(|cache| (cache.hits(), cache.misses()))
        })
        .ok()
        .flatten()
}

fn evaluate_with(
    decoded: &Decoded,
    cache: &mut BodyCache,
) -> Result<(Vec<PlateRecord>, Vec<MemberRecord>), Refusal> {
    let authored: Vec<AuthoredPlate> = decoded.plates.iter().map(|(a, _)| a.clone()).collect();
    let members: Vec<AuthoredMember> = decoded.members.iter().map(|(a, _)| a.clone()).collect();
    let materials = material_lookup(&decoded.definitions);
    let (plates, _) = evaluate_committed_drafts_cached(&authored, &materials, cache)?;
    let members = evaluate_committed_members_cached(
        &members,
        &profile_lookup(&decoded.definitions),
        &materials,
        cache,
    )?;
    Ok((plates, members))
}

/// The committed plates the kernel cannot evaluate, listed as authored-only records, over this
/// thread's [`BODIES`] cache: the second pass of an inspection reuses the bodies the first pass
/// evaluated instead of paying for them twice. The refusals are those of
/// `steel::engine::plate_draft::evaluate_committed_drafts`.
pub(crate) fn evaluate_committed_drafts_with_cache(
    decoded: &Decoded,
) -> Result<Vec<UnsupportedPlate>, Refusal> {
    let authored: Vec<AuthoredPlate> = decoded.plates.iter().map(|(a, _)| a.clone()).collect();
    let materials = material_lookup(&decoded.definitions);
    let shared = BODIES.try_with(|cache| {
        cache
            .try_borrow_mut()
            .ok()
            .map(|mut cache| evaluate_committed_drafts_cached(&authored, &materials, &mut cache))
    });
    match shared {
        Ok(Some(result)) => result
            .map(|(_, unsupported)| unsupported)
            .map_err(Refusal::from),
        // The thread is ending or the cache is in use further up the stack: evaluate with a
        // cache of this call alone rather than fail.
        Ok(None) | Err(_) => {
            evaluate_committed_drafts_cached(&authored, &materials, &mut BodyCache::new())
                .map(|(_, unsupported)| unsupported)
                .map_err(Refusal::from)
        }
    }
}

/// The quantity record the engine expects for a plate: its quantities under the signature of its
/// shape inputs.
pub(crate) fn plate_record(record: &PlateRecord) -> QuantityRecord {
    steel::engine::quantity::plate_record(
        &record.authored,
        record.body.algorithm(),
        &record.quantities,
    )
}

/// The quantity record the engine expects for a member.
pub(crate) fn member_record(record: &MemberRecord) -> QuantityRecord {
    steel::engine::quantity::member_record(
        &record.authored,
        &record.body.profile,
        &record.quantities,
    )
}

/// What the derived layer stores for a quantity record, and what a reader found.
pub(crate) fn stored_quantities(record: &QuantityRecord) -> StoredQuantities {
    StoredQuantities {
        volume_mm3: record.volume_mm3,
        volume_status: record.volume_status.to_owned(),
        mass_kg: record.mass_kg,
        mass_status: record.mass_status.to_owned(),
        shape_signature: record.shape_signature,
        mass_signature: record.mass_signature,
        algorithm: record.algorithm.clone(),
    }
}

/// The stored record of one element next to what the engine computes now, and how fresh it is.
#[derive(Debug, Clone, PartialEq)]
pub struct QuantityReport {
    /// What the derived layer stores, if anything.
    pub stored: Option<StoredRecord>,
    /// What the engine computes from the present inputs.
    pub expected: QuantityRecord,
    /// Freshness of the stored volume and mass.
    pub assessment: Assessment,
}

/// The committed derived mesh of every plate and member must be the kernel's mesh of its
/// authored inputs, and a stored quantity record must be the engine's or, outside `strict` mode,
/// is reported as stale. Publishing is strict: a layer whose stored quantities disagree with the
/// kernel cannot become a revision.
pub(crate) fn verify_derived(
    records: &[PlateRecord],
    member_records: &[MemberRecord],
    decoded: &Decoded,
    strict: bool,
) -> Result<BTreeMap<ElementId, QuantityReport>, Refusal> {
    let supported: BTreeSet<_> = records.iter().map(|p| p.authored.id).collect();
    for (authored, mesh) in &decoded.plates {
        if !supported.contains(&authored.id)
            && (mesh.is_some() || decoded.derived_elements.contains(&authored.id))
        {
            return Err(integrity("unsupported plate has partial derived results"));
        }
    }
    let found: BTreeMap<ElementId, &Option<DerivedMesh>> = decoded
        .plates
        .iter()
        .map(|(a, m)| (a.id, m))
        .chain(decoded.members.iter().map(|(a, m)| (a.id, m)))
        .collect();
    // T01.8: a bound member's stored mesh is the world snapshot of its last binding event.
    // Its live world geometry is derived at read time from the grid frame, and a shared-grid
    // edit never rewrites the member, so the snapshot is allowed to lag until the release
    // re-materializes both the world axis and the mesh.
    let bound: BTreeSet<_> = decoded
        .members
        .iter()
        .filter(|(a, _)| a.follow.is_some())
        .map(|(a, _)| a.id)
        .collect();
    let expected = records
        .iter()
        .map(|r| (r.authored.id, &r.body.solid, plate_record(r), false))
        .chain(
            member_records
                .iter()
                .map(|r| (r.authored.id, &r.body.solid, member_record(r), true)),
        );
    let mut reports = BTreeMap::new();
    for (id, solid, record, is_member) in expected {
        let mesh = kernel_mesh(solid)?;
        let Some(Some(actual)) = found.get(&id) else {
            return Err(integrity("element has no derived mesh"));
        };
        if !bound.contains(&id) && !actual.same_geometry(&mesh) {
            return Err(integrity("derived mesh differs from the kernel result"));
        }
        let assessment = assess(actual.stored.as_ref(), &record);
        // A record that an earlier slice wrote for a member (a superseded algorithm label) is a
        // stale value to recompute, not a layer that cannot be published. Plate algorithms did
        // not change, so a plate carrying such a label is a wrong record like any other.
        let superseded = is_member
            && actual
                .stored
                .as_ref()
                .is_some_and(|s| is_superseded_algorithm(&s.algorithm));
        // A bound member's stored quantities are the snapshot of its last binding event and
        // re-materialize with the mesh at the release (T01.8), like the world snapshot above.
        if strict
            && actual.stored.is_some()
            && !superseded
            && !bound.contains(&id)
            && (assessment.volume != Freshness::Current || assessment.mass != Freshness::Current)
        {
            return Err(integrity("stored quantities differ from the kernel's"));
        }
        reports.insert(
            id,
            QuantityReport {
                stored: actual.stored.clone(),
                expected: record,
                assessment,
            },
        );
    }
    Ok(reports)
}

fn evidence(
    index: &beamcraft_layer_engine::index::ElementIndex,
    root_layer: &str,
    schema: ContentDigest,
) -> IndexEvidence {
    let token = index.token();
    IndexEvidence {
        project: token.identity.project.clone(),
        workspace: token.identity.workspace.clone(),
        generation: token.identity.generation,
        pinned_revision: token.identity.revision,
        root_layer: root_layer.to_owned(),
        schema,
        complete: token.completeness == Completeness::Complete,
        structure_digest: token.structure_digest,
        prim_count: token.prim_count as u64,
    }
}

fn reject(error: impl Into<Refusal>) -> ContentRejection {
    let error: Refusal = error.into();
    ContentRejection {
        code: error.code,
        message: error.message,
    }
}

/// Opens exactly the committed bytes in a fresh reader and derives everything from them, so the
/// index and the verified plates cannot be stale, partial or foreign.
pub(crate) struct PlateVerifier;

impl ContentVerifier for PlateVerifier {
    fn verify(&self, request: &VerifyRequest<'_>) -> Result<IndexEvidence, ContentRejection> {
        let assets = request
            .layers
            .iter()
            .map(|l| Asset {
                name: l.name.into(),
                digest: l.digest,
                bytes: l.bytes.to_vec(),
            })
            .collect();
        let pinned = match request.pinned_revision {
            Some(base) => base,
            None => initial_pin().map_err(reject)?,
        };
        let external = request
            .layers
            .iter()
            .filter(|l| l.role == LayerRole::External)
            .map(|l| l.name.to_owned())
            .collect();
        let open = open_request(
            request.root_layer,
            request.project.as_str(),
            request.workspace.as_str(),
            pinned,
            request.generation,
            assets,
            &external,
        )
        .map_err(reject)?;
        let control = control();
        let schema = schema_identity().map_err(reject)?;
        if schema.digest != request.schema {
            return Err(reject(integrity(
                "draft schema is not the admitted U02 schema",
            )));
        }
        let mut reader = Reader::default();
        let (opened, _) = reader
            .open_validated(open, schema, &control)
            .map_err(reject)?;
        // D1: a recorded ProjectId is the revision's own, so a stored record can never disagree
        // with the project of the manifest, nor change between revisions of one project.
        if let Some(recorded) = project_record(&opened.metadata).map_err(reject)?
            && recorded != request.project.as_str()
        {
            return Err(reject(integrity(
                "the project record differs from the revision's project",
            )));
        }
        let index = reader
            .element_index(&opened.context, &control)
            .map_err(reject)?;
        reader.verify_index(&index, &control).map_err(reject)?;
        let decoded = decode(&reader, &opened, &control).map_err(reject)?;
        let (records, member_records) = evaluate_decoded(&decoded).map_err(reject)?;
        verify_derived(&records, &member_records, &decoded, true).map_err(reject)?;
        Ok(evidence(&index, request.root_layer, request.schema))
    }
}

/// Inputs of one `create_plate` call beyond the command itself.
#[derive(Debug, Clone)]
pub struct CreateRequest {
    /// The logical operation. A retry with the same id and identical content is a replay.
    pub op_id: OpId,
    /// Identity of the revision this call creates. Only used when the call creates one.
    pub revision_id: RevisionId,
    /// The creating actor (trusted context, `bim:createdBy`).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet. Ignored otherwise: the store's wins.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet. Ignored otherwise.
    pub workspace: WorkspaceId,
    /// The command.
    pub command: CreatePlate,
}

/// Result of `create_plate`.
#[derive(Debug, Clone, PartialEq)]
pub struct Created {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The element the command created (or created earlier).
    pub plate: PlateRecord,
    /// The revision that holds it.
    pub revision: RevisionSummary,
    /// The footprint the engine declared; `None` for a replay, which applies nothing.
    pub footprint: Option<Footprint>,
}

/// Revision id, sequence and manifest digest the host ledger recorded for an operation.
pub(crate) type Recorded = (String, u64, ContentDigest);

fn prior_op(
    store: &RevisionStore,
    op: &Uuid7,
    command: &CreatePlate,
    head_plates: &[PlateRecord],
) -> Result<(PriorOp, Option<Recorded>), Refusal> {
    prior_op_with(store, op, || {
        // The recorded request is reconstructed from the element of that id in the head
        // model; an absent element can never match, so the command is reuse.
        match head_plates.iter().find(|r| r.authored.id == command.new_id) {
            Some(record) => Ok(record.authored.to_command().content_fingerprint()?),
            None => digest_of(b"no accepted request with this element id"),
        }
    })
}

/// What the host ledger proved about an operation id. `fingerprint` reconstructs the content
/// fingerprint of the accepted request from the head model and is only called for a committed
/// operation.
pub(crate) fn prior_op_with(
    store: &RevisionStore,
    op: &Uuid7,
    fingerprint: impl FnOnce() -> Result<ContentDigest, Refusal>,
) -> Result<(PriorOp, Option<Recorded>), Refusal> {
    match store.query_outcome(op)? {
        Outcome::Committed {
            revision,
            sequence,
            manifest,
            ..
        } => {
            let fingerprint = fingerprint()?;
            Ok((
                PriorOp::Accepted { fingerprint },
                Some((revision.as_str().to_owned(), sequence, manifest)),
            ))
        }
        // A command carried by a batch has no ledger record of its own; its acceptance and
        // request fingerprint come from the batch revision's evidence bindings.
        Outcome::NotFound => match crate::command_evidence::carried(store, op)? {
            Some((fingerprint, info)) => Ok((
                PriorOp::Accepted { fingerprint },
                Some((
                    info.revision().to_string(),
                    info.sequence(),
                    info.manifest_digest(),
                )),
            )),
            None => Ok((PriorOp::Unseen, None)),
        },
        Outcome::Aborted { .. } => Ok((PriorOp::Unseen, None)),
        Outcome::Unknown => Err(Refusal::new(
            ErrorCode::OutcomeUnknown,
            "the operation id may or may not have been committed; run recover-revision",
        )),
    }
}

/// The definitions an element was bound to by an operation that the host ledger accepted.
#[derive(Debug, Clone)]
pub struct AcceptedBinding {
    /// The profile the element pins (members only).
    pub profile: Option<ContentDigest>,
    /// The material the element pins, if any.
    pub material: Option<ContentDigest>,
    /// The definitions of the head revision, to read the names of those digests.
    pub definitions: BTreeMap<ContentDigest, DefinitionRecord>,
}

/// What an already accepted operation bound its element to, so that a retry by name replays the
/// original binding instead of resolving the name again (a definition published since may make
/// the name ambiguous). `None` when the ledger has not committed the operation or the head has no
/// plate or member with this id; the caller then resolves names normally and the engine's
/// content fingerprint decides replay or `OP_ID_REUSE`. An uncertain outcome is
/// `OUTCOME_UNKNOWN`, as for admission.
pub fn accepted_binding(
    store: &RevisionStore,
    op_id: &OpId,
    element: &ElementId,
) -> Result<Option<AcceptedBinding>, Refusal> {
    match store.query_outcome(&host_uuid(&op_id.to_string())?)? {
        Outcome::Committed { .. } => {}
        Outcome::Aborted { .. } | Outcome::NotFound => return Ok(None),
        Outcome::Unknown => {
            return Err(Refusal::new(
                ErrorCode::OutcomeUnknown,
                "the operation id may or may not have been committed; run recover-revision",
            ));
        }
    }
    let revision = match store.open() {
        Ok(revision) => revision,
        Err(RevisionError::NoRevision) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let control = control();
    let request = open_base(&base_of(&revision)?)?;
    let mut reader = Reader::default();
    let opened = reader.open(request, &control)?;
    let decoded = decode(&reader, &opened, &control)?;
    let bound = decoded
        .plates
        .iter()
        .find(|(p, _)| p.id == *element)
        .map(|(p, _)| (None, p.material))
        .or_else(|| {
            decoded
                .members
                .iter()
                .find(|(m, _)| m.id == *element)
                .map(|(m, _)| (Some(m.profile), m.material))
        });
    Ok(bound.map(|(profile, material)| AcceptedBinding {
        profile,
        material,
        definitions: decoded.definitions,
    }))
}

/// The revision a replayed operation reports: the head when it is that revision, otherwise the
/// summary the ledger recorded.
pub(crate) fn replay_summary(
    head: &Option<Revision>,
    recorded: Option<Recorded>,
) -> Result<RevisionSummary, Refusal> {
    match (head, recorded) {
        (Some(revision), Some((id, _, _))) if revision.info().revision().as_str() == id => {
            Ok(summarize(revision.info()))
        }
        (_, Some((revision_id, sequence, manifest_digest))) => Ok(RevisionSummary {
            revision_id,
            sequence,
            manifest_digest,
            details: None,
        }),
        _ => Err(integrity("replay without a recorded revision")),
    }
}

/// The evaluated record a U12 mesh change draws its full body and levels from. Borrowed, so a
/// command never clones a body to describe its own mesh.
pub(crate) enum PartSource<'a> {
    /// A plate.
    Plate(&'a PlateRecord),
    /// A beam or a column.
    Member(&'a MemberRecord),
}

impl<'a> From<&'a steel::engine::part::PartRecord> for PartSource<'a> {
    fn from(part: &'a steel::engine::part::PartRecord) -> Self {
        match part {
            steel::engine::part::PartRecord::Plate(r) => Self::Plate(r),
            steel::engine::part::PartRecord::Member(r) => Self::Member(r),
        }
    }
}

impl<'a> From<&'a PlateRecord> for PartSource<'a> {
    fn from(r: &'a PlateRecord) -> Self {
        Self::Plate(r)
    }
}

impl<'a> From<&'a Box<PlateRecord>> for PartSource<'a> {
    fn from(r: &'a Box<PlateRecord>) -> Self {
        Self::Plate(r)
    }
}

impl<'a> From<&'a Box<MemberRecord>> for PartSource<'a> {
    fn from(r: &'a Box<MemberRecord>) -> Self {
        Self::Member(r)
    }
}

impl<'a> From<&'a MemberRecord> for PartSource<'a> {
    fn from(r: &'a MemberRecord) -> Self {
        Self::Member(r)
    }
}

/// The U12 mesh change of a steel part (U02): its body, the quantity record of its kind, and the
/// representation levels that differ from the body (axis, simplified, reduced; the full body
/// itself is the render level through the purpose the storage layer authors). Each level is one
/// more bounded kernel evaluation of the same record with the display-only operations cleared;
/// a level the kernel refuses, or one whose body repeats another level, is not authored.
pub(crate) fn part_mesh_change<'a>(part: impl Into<PartSource<'a>>) -> Result<Change, Refusal> {
    let part = part.into();
    let (id, solid, record, axis) = match &part {
        PartSource::Plate(r) => (&r.authored.id, &r.body.solid, plate_record(r), None),
        PartSource::Member(r) => (
            &r.authored.id,
            &r.body.solid,
            member_record(r),
            Some(r.authored.axis_points_mm.clone()),
        ),
    };
    let full = solid.digest();
    let (reduced, proxy) = match &part {
        PartSource::Plate(r) => {
            let mut reduced_inputs = r.authored.clone();
            reduced_inputs.holes_mm = Vec::new();
            reduced_inputs.hole_records = Vec::new();
            let mut proxy_inputs = reduced_inputs.clone();
            proxy_inputs.cuts = Vec::new();
            let reduced = steel::engine::command::evaluate_plate(&reduced_inputs)
                .ok()
                .and_then(|b| level_mesh(&r.authored.id, &b.solid, full));
            let proxy = steel::engine::command::evaluate_plate(&proxy_inputs)
                .ok()
                .and_then(|b| level_mesh(&r.authored.id, &b.solid, full));
            (reduced, proxy)
        }
        PartSource::Member(r) => {
            let mut reduced_inputs = r.authored.clone();
            reduced_inputs.hole_records = Vec::new();
            let mut proxy_inputs = reduced_inputs.clone();
            proxy_inputs.cuts = Vec::new();
            let reduced =
                steel::engine::member::evaluate_member(&reduced_inputs, r.body.profile.clone())
                    .ok()
                    .and_then(|b| level_mesh(&r.authored.id, &b.solid, full));
            let proxy =
                steel::engine::member::evaluate_member(&proxy_inputs, r.body.profile.clone())
                    .ok()
                    .and_then(|b| level_mesh(&r.authored.id, &b.solid, full));
            (reduced, proxy)
        }
    };
    // The proxy level repeats the reduced one exactly when no cut separates the two bodies; one
    // prim per distinct body keeps the layer bytes inside the recorded budgets.
    let proxy = match (&reduced, proxy) {
        (Some(r), Some(p)) if r.shape_key == p.shape_key => None,
        (_, proxy) => proxy,
    };
    mesh_change(id, solid, &record, reduced, proxy, axis)
}

/// One U12 level body, or `None` when the body repeats the full one (`full`) or cannot be built.
fn level_mesh(
    id: &ElementId,
    solid: &SolidMesh,
    full: ContentDigest,
) -> Option<Box<beamcraft_layer_engine::authored::Mesh>> {
    if solid.digest() == full {
        return None;
    }
    let mesh = kernel_mesh(solid).ok()?;
    let indices = mesh
        .indices
        .iter()
        .map(|i| i32::try_from(*i))
        .collect::<Result<_, _>>()
        .ok()?;
    Some(Box::new(beamcraft_layer_engine::authored::Mesh {
        id: id.to_string(),
        shape_key: solid.digest(),
        quantities: None,
        points_mm: mesh.points,
        face_counts: vec![3; mesh.counts.len()],
        indices,
        reduced: None,
        proxy: None,
        axis: None,
    }))
}

/// The U02 mesh change of a body with no U12 levels: a lofted plate (A11), whose authored record
/// is not a re-evaluable plate shape this slice.
pub(crate) fn plain_mesh_change(
    id: &ElementId,
    solid: &SolidMesh,
    record: &QuantityRecord,
) -> Result<Change, Refusal> {
    mesh_change(id, solid, record, None, None, None)
}

/// The U02 mesh change of a kernel body.
pub(crate) fn mesh_change(
    id: &ElementId,
    solid: &SolidMesh,
    record: &QuantityRecord,
    reduced: Option<Box<beamcraft_layer_engine::authored::Mesh>>,
    proxy: Option<Box<beamcraft_layer_engine::authored::Mesh>>,
    axis: Option<Vec<[f64; 3]>>,
) -> Result<Change, Refusal> {
    let mesh = kernel_mesh(solid)?;
    Ok(Change::Mesh(beamcraft_layer_engine::authored::Mesh {
        id: id.to_string(),
        shape_key: solid.digest(),
        quantities: Some(stored_quantities(record)),
        points_mm: mesh.points.clone(),
        face_counts: vec![3; mesh.counts.len()],
        indices: mesh
            .indices
            .iter()
            .map(|i| i32::try_from(*i))
            .collect::<Result<_, _>>()
            .map_err(|_| integrity("mesh index does not fit"))?,
        reduced,
        proxy,
        axis,
    }))
}

/// The layer engine's own write set must lie inside the footprint the engine declared. U11: a
/// geometry asset's content identity is an engine-completed transfer write, derived
/// mechanically from the batch's own mesh buffers; it never narrows a caller claim, and
/// `publish_revision` carries the same entries into the persisted evidence.
pub(crate) fn check_footprint(prepared: &Prepared, declared: &Footprint) -> Result<(), Refusal> {
    let mut observed = std::collections::BTreeSet::new();
    for item in &prepared.writes {
        let Some(entry) = layer_entry(item) else {
            return Err(integrity("layer engine footprint names an unknown target"));
        };
        if matches!(entry.target, Target::Definition(_)) && entry.group == Group::Derived {
            continue;
        }
        observed.insert(entry);
    }
    if !declared.covers_writes(&observed) {
        return Err(integrity(
            "layer engine writes more than the engine footprint declares",
        ));
    }
    Ok(())
}

/// Completes a declared footprint with the immutable geometry assets (U11) the prepared batch
/// transfers: one `Definition` derived-group write per distinct body. The declared set is only
/// ever widened, and the 4096-entry bound still applies.
pub(crate) fn with_transfer_assets(
    declared: &Footprint,
    prepared: &Prepared,
) -> Result<Footprint, Refusal> {
    let entries: Vec<Entry> = prepared
        .writes
        .iter()
        .filter_map(|item| {
            layer_entry(item).filter(|entry| {
                matches!(entry.target, Target::Definition(_)) && entry.group == Group::Derived
            })
        })
        .collect();
    declared.plus(&entries).map_err(Refusal::from)
}

fn layer_group(group: LayerGroup) -> Group {
    match group {
        LayerGroup::Lifecycle => Group::Lifecycle,
        LayerGroup::Label => Group::Label,
        LayerGroup::ShapeInputs => Group::ShapeInputs,
        LayerGroup::Placement => Group::Placement,
        LayerGroup::Material => Group::MaterialRef,
        LayerGroup::Derived => Group::Derived,
        LayerGroup::Relationship => Group::Relationship,
        LayerGroup::Attributes => Group::Attributes,
    }
}

fn layer_entry(item: &beamcraft_layer_engine::authored::Footprint) -> Option<Entry> {
    let target = match ElementId::parse(&item.identity) {
        Ok(id) => Target::Element(id),
        Err(_) if item.identity == beamcraft_layer_engine::authored::ATTR_SCHEMA_IDENTITY => {
            Target::AttrSchema
        }
        Err(_) => Target::Definition(item.identity.parse().ok()?),
    };
    Some(Entry {
        target,
        group: layer_group(item.group),
    })
}

/// Creates one plate and publishes it as the next revision of the store, or replays it.
///
/// Steps, each failing closed: open and verify the head; decide replay from the host ledger;
/// engine admission (`CreatePlate` validation, a pinned material resolved from the definitions
/// of the head, kernel body, footprint); U02 authoring of the
/// model and derived layers over the head's layers; check that the layer engine's own write set
/// is inside the engine's declared footprint; publish layer blobs; commit through U06/U07 with
/// the verifier above (U03 index, structural validation, kernel re-evaluation of every plate);
/// `hook` observes the commit points for fault injection (pass `&mut NoFault` in production).
pub fn create_plate(
    store: &RevisionStore,
    request: &CreateRequest,
    hook: &mut dyn CommitHook,
) -> Result<Created, Refusal> {
    let control = control();
    let (head, base) = load_base(store, &request.project, &request.workspace)?;
    let base_request = open_base(&base)?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let (head_records, head_members, definitions) = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        let decoded = decode(&reader, &opened, &control)?;
        let (records, members) = evaluate_decoded(&decoded)?;
        (records, members, decoded.definitions)
    };
    let op_host = host_uuid(&request.op_id.to_string())?;
    let (prior, recorded) = prior_op(store, &op_host, &request.command, &head_records)?;
    let mut existing = ids(&head_records);
    existing.extend(head_members.iter().map(|m| m.authored.id));
    let admission = admit_create_plate(
        request.op_id,
        &request.command,
        prior,
        &|id: &ElementId| existing.contains(id),
        &material_lookup(&definitions),
    )?;
    let transaction = match admission {
        Admission::Replay => {
            let record = head_records
                .into_iter()
                .find(|r| r.authored.id == request.command.new_id)
                .ok_or_else(|| integrity("replayed element is absent from the head revision"))?;
            return Ok(Created {
                replayed: true,
                plate: record,
                revision: replay_summary(&head, recorded)?,
                footprint: None,
            });
        }
        Admission::Apply(transaction) => *transaction,
    };
    let outcome = &transaction.outcome;
    let record = PlateRecord {
        authored: outcome.authored.clone(),
        body: outcome.body.clone(),
        quantities: outcome.quantities,
    };
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let id_text = outcome.authored.id.to_string();
    let placement = outcome.authored.placement;
    let [qx, qy, qz, qw] = placement.orientation_xyzw;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: request.op_id.to_string(),
            actor: request.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes: vec![
                Change::PartClass {
                    id: outcome.authored.id.to_string(),
                    class: outcome.authored.class,
                },
                Change::Create(Element {
                    id: id_text,
                    name: outcome.authored.name.clone(),
                    shape: steel_layer::plate(PlateShape {
                        contour_mm: outcome.authored.contour_points_mm.clone(),
                        thickness_mm: outcome.authored.thickness_mm,
                        thickness_side: outcome.authored.thickness_side,
                        corners: outcome.authored.corners.clone(),
                        // A create carries no operation records (F04 section 4).
                        bends: Vec::new(),
                        holes: outcome
                            .authored
                            .holes_mm
                            .iter()
                            .map(|h| h.iter().map(|[x, y]| [*x, *y, 0.0]).collect())
                            .collect(),
                        cuts: Vec::new(),
                        hole_records: Vec::new(),
                    }),
                    placement: LayerPlacement {
                        translation_mm: placement.translation_mm,
                        orientation_xyzw: [qx, qy, qz, qw],
                    },
                    material: outcome.authored.material,
                }),
                part_mesh_change(&record)?,
            ],
        },
        &control,
    )?;
    check_footprint(&prepared, &outcome.footprint)?;
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &transaction.outcome.footprint,
            fingerprint: transaction.outcome.fingerprint,
            prepared: &prepared,
            schema,
            project: &project,
            workspace: &workspace,
            revision_id: &request.revision_id,
            op: op_host,
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    Ok(Created {
        replayed: committed.outcome == CommitOutcome::Replayed,
        plate: record,
        revision: summarize(&committed.info),
        footprint: Some(transaction.outcome.footprint.clone()),
    })
}

/// One coordination connection as the view and its replies report it (F12 PC-FRAME-001).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectionView {
    /// The connection identity.
    pub id: String,
    /// The human label of the connection.
    pub label: String,
    /// False is an unknown alignment: an explicit unavailable state that draws nothing,
    /// never an identity placement.
    pub placed: bool,
    /// False when none of the connection's elements could join the snapshot because their
    /// identities are already taken by drawn content (a repeated placement of one source, or
    /// a local element authored over a pinned id): an explicit not-drawn state, never a
    /// refusal of the whole view and never an `unknown` alignment.
    pub drawn: bool,
    /// Elements drawn from this connection; 0 unless drawn.
    pub elements: u64,
}

/// A plate as listed from a committed revision.
#[derive(Debug, Clone)]
pub struct Inspection {
    /// The verified revision.
    pub revision: RevisionSummary,
    /// Evaluated committed plates in element-id order; authored-only plates are listed separately.
    pub plates: Vec<PlateRecord>,
    /// Valid authored plates with explicit unsupported geometry and no derived results.
    pub unsupported_plates: Vec<UnsupportedPlate>,
    /// Committed beams and columns in element-id order, re-evaluated by the engine.
    pub members: Vec<MemberRecord>,
    /// Stored quantity records against the engine's, by element id.
    pub quantities: BTreeMap<ElementId, QuantityReport>,
    /// Elements that are not plates (not created by this slice).
    pub other_elements: usize,
    /// The immutable profile and material definitions of the revision, by full digest.
    pub definitions: BTreeMap<ContentDigest, DefinitionRecord>,
    /// The pinned view snapshot built from committed data.
    pub snapshot: ViewSnapshot,
    /// A reference outside the translation-only display profile. Non-view inspection still
    /// works, but a viewport must refuse the incomplete bundle rather than silently omit it.
    pub reference_view_error: Option<Refusal>,
    /// D1: the ProjectId recorded in the root layer of the revision, or `None` for a store whose
    /// first revision predates the record (never invented for it).
    pub project_record: Option<String>,
    /// D2: the levels of the revision and the level of every plate, beam and column.
    pub levels: Levels,
    /// P11: canonical definition owners and linked part instances.
    pub instances: steel::engine::instance::InstanceGraph,
    /// T01: validated project grids, without engineering bodies.
    pub grids: Vec<beamcraft_model::grid::Grid>,
    /// T02: validated construction objects, without engineering bodies.
    pub constructions: Vec<beamcraft_model::construction::ConstructionObject>,
    /// D06: validated annotations bound to features, without engineering bodies.
    pub annotations: Vec<beamcraft_model::annotation::Annotation>,
    /// The common facts of every element except levels, by id (E02).
    pub elements: BTreeMap<ElementId, ElementMeta>,
    /// Every coordination connection of the revision's descriptor, with whether it is drawn
    /// and how much of it is (issue 855).
    pub connections: Vec<ConnectionView>,
    /// The numbering marks stored on the supported parts and assemblies (A09), in element-id
    /// order; empty when nothing is numbered.
    pub marks: Vec<beamcraft_engine::numbering_approval::StoredMark>,
}

impl Inspection {
    /// Refuses consumers that require a complete geometry set instead of silently dropping
    /// authored unsupported elements from an export, total, numbering or binary view bundle.
    pub fn require_evaluated_geometry(&self) -> Result<(), Refusal> {
        if self.unsupported_plates.is_empty() {
            Ok(())
        } else {
            Err(Refusal::new(
                ErrorCode::DependencyUnavailable,
                "the revision contains plates with unsupported geometry; inspect their authored inputs",
            ))
        }
    }
}

/// Opens the head revision with verification, reads its model and derived layers in a fresh
/// reader, re-evaluates every plate with the kernel, checks the committed meshes against the
/// kernel's and builds the pinned view snapshot.
pub fn inspect(store: &RevisionStore) -> Result<Inspection, Refusal> {
    inspect_revision(&store.open()?)
}

/// [`inspect`] for one already opened and verified revision (the head or an earlier one).
pub fn inspect_revision(revision: &Revision) -> Result<Inspection, Refusal> {
    inspect_revision_observing(revision, |_| {})
}

/// Reads task evidence from the same validated and resolved prims used by model inspection.
pub(crate) fn inspect_revision_observing(
    revision: &Revision,
    observe: impl FnOnce(&[Prim]),
) -> Result<Inspection, Refusal> {
    let content = revision.manifest().content();
    let assets = content
        .entries()
        .iter()
        .map(|e| {
            Ok(Asset {
                name: e.name().into(),
                digest: e.digest(),
                bytes: revision.layer_bytes(e.name())?,
            })
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    inspect_manifest_assets_observing(
        revision.manifest(),
        revision.info().manifest_digest(),
        assets,
        observe,
    )
}

// A drawing archive has the exact source manifest and assets, but no fabricated live Revision
// or head-log record. Share the entire strict reader/kernel path with ordinary model inspection.
pub(crate) fn inspect_manifest_assets(
    manifest: &Manifest,
    digest: ContentDigest,
    assets: Vec<Asset>,
) -> Result<Inspection, Refusal> {
    inspect_manifest_assets_observing(manifest, digest, assets, |_| {})
}

fn inspect_manifest_assets_observing(
    manifest: &Manifest,
    digest: ContentDigest,
    assets: Vec<Asset>,
    observe: impl FnOnce(&[Prim]),
) -> Result<Inspection, Refusal> {
    let content = manifest.content();
    if Sha256::digest(&manifest.encode()).map_err(|_| integrity("source manifest digest failed"))?
        != digest
        || assets.len() != content.entries().len()
        || assets.iter().zip(content.entries()).any(|(asset, entry)| {
            asset.name != entry.name()
                || asset.digest != entry.digest()
                || asset.bytes.len() as u64 != entry.size()
        })
    {
        return Err(integrity(
            "source assets disagree with their exact manifest",
        ));
    }
    let external = content
        .entries()
        .iter()
        .filter(|e| e.role() == LayerRole::External)
        .map(|e| e.name().to_owned())
        .collect();
    // The pinned source layers, kept aside before the request consumes the assets: a
    // coordination connection's scene is evaluated from these verified bytes (issue 855).
    let pins: Vec<Asset> = assets
        .iter()
        .filter(|a| a.name.starts_with(crate::coordination::PIN_PREFIX))
        .cloned()
        .collect();
    let request = open_request(
        content.root_layer(),
        content.project().as_str(),
        content.workspace().as_str(),
        digest,
        content.workspace_generation(),
        assets,
        &external,
    )?;
    let control = control();
    // The structural rules (D2-V01 among them) run on the parsed stage before anything is
    // decoded, so a damaged level or project record is refused rather than reported.
    let mut reader = Reader::default();
    let (opened, _) = reader.open_validated(request, schema_identity()?, &control)?;
    let record = project_record(&opened.metadata)?;
    if record
        .as_deref()
        .is_some_and(|recorded| recorded != content.project().as_str())
    {
        return Err(integrity(
            "the project record differs from the revision's project",
        ));
    }
    let index = reader.element_index(&opened.context, &control)?;
    reader.verify_index(&index, &control)?;
    // The stored numbering marks (A09) are read from the same validated prims as everything
    // else, in the same open: the drawing export's member position marks come from here.
    let mut marks = Ok(Vec::new());
    let decoded = decode_observing(&reader, &opened, &control, |prims| {
        marks = crate::numbering_approval::marks_of_prims(prims);
        observe(prims);
    })?;
    let marks = marks?;
    let (plates, members) = evaluate_decoded(&decoded)?;
    let unsupported_plates = evaluate_committed_drafts_with_cache(&decoded)?;
    let quantities = verify_derived(&plates, &members, &decoded, false)?;
    let pin = ViewPin::new(digest, content.workspace_generation());
    let mut scene = scene_elements_with_members(&plates, &members)?;
    for (authored, _) in &decoded.lofted {
        let body = steel::engine::loft_plate::evaluate_lofted_plate(authored)?;
        scene.push(steel::engine::loft_plate::scene_element(authored, &body)?);
    }
    scene.extend(decoded.bolt_scene);
    scene.sort_by_key(beamcraft_engine::SceneElement::id);
    let reference_view_error = match decoded.reference_scene {
        Ok(references) => {
            scene.extend(references);
            None
        }
        Err(error) => Some(error),
    };
    // The coordination connections of this revision (issue 855): a declared alignment draws
    // its pinned source revision placed by that alignment; an unknown alignment is an
    // explicit unavailable state that draws nothing (F12 PC-FRAME-001). A connection whose
    // element identities are already taken by drawn content (a repeated placement of one
    // source, or a local element authored over a pinned id) is listed as not drawn and never
    // refuses the view: the store's own and the first drawn occurrence stay inspectable.
    let descriptor = beamcraft_layer_engine::authored::descriptor::descriptor_of(&opened.metadata)?;
    let mut connections = Vec::new();
    let mut drawn_ids: BTreeSet<ElementId> = scene.iter().map(|element| element.id).collect();
    if let Some(descriptor) = descriptor {
        for record in &descriptor.connections {
            let Some(placement) = record.placement else {
                connections.push(ConnectionView {
                    id: record.id.to_string(),
                    label: record.label.clone(),
                    placed: false,
                    drawn: false,
                    elements: 0,
                });
                continue;
            };
            let placed = pinned_connection_scene(record, placement, &pins)?;
            let free = placed
                .iter()
                .all(|element| !drawn_ids.contains(&element.id));
            if !free {
                connections.push(ConnectionView {
                    id: record.id.to_string(),
                    label: record.label.clone(),
                    placed: true,
                    drawn: false,
                    elements: 0,
                });
                continue;
            }
            let elements = u64::try_from(placed.len())
                .map_err(|_| Refusal::new(ErrorCode::LimitExceeded, "a connection is too large"))?;
            drawn_ids.extend(placed.iter().map(|element| element.id));
            scene.extend(placed);
            connections.push(ConnectionView {
                id: record.id.to_string(),
                label: record.label.clone(),
                placed: true,
                drawn: true,
                elements,
            });
        }
    }
    let snapshot = ViewSnapshot::build(pin, scene, &Limits::default())
        .map_err(|e| Refusal::new(e.f04_code(), "view snapshot could not be built"))?;
    Ok(Inspection {
        revision: summarize_manifest(manifest, digest),
        plates,
        unsupported_plates,
        members,
        quantities,
        other_elements: decoded.other_elements,
        definitions: decoded.definitions,
        snapshot,
        reference_view_error,
        project_record: record,
        levels: decoded.levels,
        instances: decoded.instances,
        grids: decoded.grids,
        constructions: decoded.constructions,
        annotations: decoded.annotations,
        elements: decoded.elements,
        connections,
        marks,
    })
}

/// The scene of one connection's pinned source revision, placed by the connection's declared
/// rigid transform into this store's frame (issue 855, F12 PC-FRAME-001): the same decode and
/// kernel evaluation a source store's own view runs, over the verified pinned bytes, then
/// composed `connection ∘ element` per element. The record must agree with the revision's
/// pinned entries (PC-REV-001); an unknown alignment never reaches this function. A kernel
/// result that cannot be evaluated refuses, so the view never draws a connection partially.
fn pinned_connection_scene(
    record: &ConnectionRecord,
    placement: ConnectionPlacement,
    pins: &[Asset],
) -> Result<Vec<SceneElement>, Refusal> {
    let control = control();
    let mut assets = Vec::with_capacity(record.layers.len());
    for (source_layer, digest) in &record.layers {
        let name = crate::coordination::entry_name(record, source_layer);
        let asset = pins.iter().find(|a| a.name == name).ok_or_else(|| {
            Refusal::new(
                ErrorCode::DependencyUnavailable,
                "a pinned source layer entry is missing",
            )
        })?;
        if asset.digest.to_string() != *digest {
            return Err(integrity(
                "a pinned entry disagrees with the connection record",
            ));
        }
        assets.push(Asset {
            name,
            digest: asset.digest,
            bytes: asset.bytes.clone(),
        });
    }
    let request = open_request(
        &crate::coordination::entry_name(record, ROOT_LAYER),
        &record.source_project.to_string(),
        &record.source_workspace.to_string(),
        record
            .manifest
            .parse::<ContentDigest>()
            .map_err(|_| integrity("the pinned manifest digest is malformed"))?,
        0,
        assets,
        &BTreeSet::new(),
    )?;
    let mut reader = Reader::default();
    let (opened, _) = reader.open_validated(request, schema_identity()?, &control)?;
    let index = reader.element_index(&opened.context, &control)?;
    reader.verify_index(&index, &control)?;
    let decoded = decode(&reader, &opened, &control)?;
    let (plates, members) = evaluate_decoded(&decoded)?;
    let mut scene = scene_elements_with_members(&plates, &members)?;
    for (authored, _) in &decoded.lofted {
        let body = steel::engine::loft_plate::evaluate_lofted_plate(authored)?;
        scene.push(steel::engine::loft_plate::scene_element(authored, &body)?);
    }
    scene.extend(decoded.bolt_scene);
    scene.extend(decoded.reference_scene?);
    let scene = steel::engine::committed::place_by_connection(scene, &placement)?;
    Ok(scene)
}

#[cfg(test)]
mod tests {
    use super::*;
    use beamcraft_layer_engine::Property;

    fn prim(properties: Vec<Property>) -> Prim {
        Prim {
            path: "/World/Steel/E_0".into(),
            element_id: None,
            type_name: None,
            active: true,
            kind: None,
            display_name: None,
            instanceable: false,
            properties,
            relationships: Vec::new(),
            sources: Vec::new(),
        }
    }

    fn property(name: &str, value: Option<Value>) -> Property {
        Property {
            name: name.into(),
            type_name: "double3[]".into(),
            value,
            interpolation: None,
        }
    }

    fn mesh(points: usize, counts: Vec<i64>, indices: Vec<i64>) -> DerivedMesh {
        DerivedMesh {
            points: vec![[0.0, 0.0, 0.0]; points],
            counts,
            indices,
            shape_key: String::new(),
            orientation: "rightHanded".into(),
            subdivision: "none".into(),
            stored: None,
        }
    }

    #[test]
    fn only_a_triangle_mesh_with_valid_indices_is_published() {
        let good = published_mesh(&mesh(3, vec![3], vec![0, 1, 2])).unwrap();
        assert_eq!(good.triangles, [[0, 1, 2]]);
        for bad in [
            mesh(0, vec![3], vec![0, 1, 2]),
            mesh(3, vec![], vec![]),
            mesh(4, vec![4], vec![0, 1, 2, 3]),
            mesh(3, vec![3], vec![0, 1, 3]),
            mesh(3, vec![3], vec![0, 1, -1]),
            mesh(3, vec![3], vec![0, 1]),
            mesh(3, vec![3, 3], vec![0, 1, 2]),
        ] {
            assert!(published_mesh(&bad).is_none());
        }
        let mut nan = mesh(3, vec![3], vec![0, 1, 2]);
        nan.points[0][0] = f32::NAN;
        assert!(published_mesh(&nan).is_none());
    }

    #[test]
    fn a_placement_is_rigid_only_in_the_pose_form() {
        let numbers = |name: &str, ty: &str, values: &[f64]| Property {
            name: name.into(),
            type_name: ty.into(),
            value: Some(Value::Array(
                values.iter().map(|v| Value::Number(*v)).collect(),
            )),
            interpolation: None,
        };
        let order = |ops: &[&str]| Property {
            name: "xformOpOrder".into(),
            type_name: "token[]".into(),
            value: Some(Value::Array(
                ops.iter().map(|o| Value::Text((*o).into())).collect(),
            )),
            interpolation: None,
        };
        let translate = numbers("xformOp:translate", "double3", &[1.0, 2.0, 3.0]);
        let orient = numbers("xformOp:orient", "quatd", &[1.0, 0.0, 0.0, 0.0]);
        let pose_order = order(&["xformOp:translate", "xformOp:orient"]);
        assert_eq!(placement_read(&prim(Vec::new())), PlacementRead::Absent);
        let rigid = placement_read(&prim(vec![
            translate.clone(),
            orient.clone(),
            pose_order.clone(),
        ]));
        assert_eq!(
            rigid,
            PlacementRead::Rigid(beamcraft_model::command::Placement {
                translation_mm: [1.0, 2.0, 3.0],
                orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
            })
        );
        // A missing half, another order and an additional operation are not the pose form.
        for properties in [
            vec![translate.clone(), pose_order.clone()],
            vec![
                translate.clone(),
                orient.clone(),
                order(&["xformOp:orient", "xformOp:translate"]),
            ],
            vec![
                translate.clone(),
                orient.clone(),
                pose_order.clone(),
                numbers("xformOp:scale:bimUnits", "double3", &[1.0, 1.0, 1.0]),
            ],
            vec![translate, orient],
        ] {
            assert_eq!(placement_read(&prim(properties)), PlacementRead::Other);
        }
    }

    #[test]
    fn a_hole_declaration_without_a_value_is_a_damaged_record_not_no_holes() {
        assert_eq!(
            decode_holes(&prim(Vec::new())).unwrap(),
            Vec::<Vec<[f64; 2]>>::new()
        );
        let lone = prim(vec![property("steel:plate:holePointsMm", None)]);
        assert!(decode_holes(&lone).is_err());
        let lone_counts = prim(vec![property("steel:plate:holeVertexCounts", None)]);
        assert!(decode_holes(&lone_counts).is_err());
    }
}
