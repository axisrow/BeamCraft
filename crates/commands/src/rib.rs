// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Issue 947.4: the plates a bound end plate owns and drives, and the two sides of one joint.
//!
//! A rib is one plate of the end plate component, the haunch under the beam or a stiffener plate,
//! with the fillet workshop weld that joins it to the end plate's beam. Its record names the owner,
//! so the joint stays one component. No size lives on the record: the plate keeps its contour, a
//! right triangle or a rectangle with its right angle at the plate's origin, so its legs are the
//! length and the depth. [`edit_rib`] rewrites that contour through the owner in one revision, the
//! weld follows its contact line (A15), and the layer engine refuses every other write to the rib.
//! A sides record declares the two end plates of one column the two sides of one joint: an edit
//! through it reaches the rib of each side in the same revision, or writes nothing.
//! The caller places and orients the plate when it binds it; the owner drives its contour alone.

use crate::definition::{material_lookup, profile_lookup};
use crate::plate::{
    Decoded, check_footprint, decode, evaluate_decoded, part_mesh_change, prior_op_with, property,
    replay_summary,
};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::footprint::{Entry, Footprint, Group, Target};
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionStore};
use beamcraft_layer_engine::authored::{Prepare, schema_identity};
use beamcraft_layer_engine::{Control, OpenRequest, Prim, Reader};
use beamcraft_model::command::CommandError;
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use beamcraft_model::limits::PLATE_SIZE_CAP_MM;
use beamcraft_model::record::{EndPlate, Record, RecordPayload, Rib, Sides};
use session::Refusal;
use session::pipeline::{
    base_of, control, digest_of, host_uuid, integrity, load_base, open_base, summarize,
};
use std::collections::BTreeMap;
use steel::engine::command::AuthoredPlate;
use steel::engine::committed::{MemberRecord, PlateRecord};
use steel::engine::part::PartRecord;
use steel::engine::transaction::PriorOp;
use steel::engine::transform::placement_to_world;
use steel::layer as steel_layer;
use steel::model::command::{
    ElementPatch, PlatePatch, WeldGeometry, WeldLine, WeldLocation, WeldSpec,
};

/// Identities of one rib edit beyond the command itself.
pub type RibContext = crate::CommandContext;

/// The outline of a rib plate in its own frame: its legs run along the plate's X (the length)
/// and Y (the depth) from the plate's origin, where they meet at a right angle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RibShape {
    /// A right triangle: the haunch under a beam.
    Triangle,
    /// A rectangle: a stiffener plate.
    Rectangle,
}

impl RibShape {
    /// The stored token of the shape.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Triangle => "triangle",
            Self::Rectangle => "rectangle",
        }
    }

    /// The shape of a stored token, and nothing else.
    pub fn of_token(token: &str) -> Option<Self> {
        match token {
            "triangle" => Some(Self::Triangle),
            "rectangle" => Some(Self::Rectangle),
            _ => None,
        }
    }

    /// The counter-clockwise contour of this shape with legs `length_mm` and `depth_mm`.
    pub fn contour(self, length_mm: f64, depth_mm: f64) -> Vec<[f64; 3]> {
        match self {
            Self::Triangle => vec![[0.0, 0.0, 0.0], [length_mm, 0.0, 0.0], [0.0, depth_mm, 0.0]],
            Self::Rectangle => vec![
                [0.0, 0.0, 0.0],
                [length_mm, 0.0, 0.0],
                [length_mm, depth_mm, 0.0],
                [0.0, depth_mm, 0.0],
            ],
        }
    }
}

/// The shape and the two legs a plate stores, or why the plate is no supported rib: it is a
/// plain plate (no hole, cut, corner treatment or bend) whose contour is one of the two shapes.
pub fn of_plate(plate: &AuthoredPlate) -> Result<(RibShape, f64, f64), CommandError> {
    let unsupported = || {
        CommandError::new(
            ErrorCode::UnsupportedGeometry,
            "contour_points_mm",
            "a rib is a plain plate whose contour is a right triangle or a rectangle with its \
             right angle at the plate origin",
        )
    };
    if !plate.holes_mm.is_empty()
        || !plate.hole_records.is_empty()
        || !plate.cuts.is_empty()
        || !plate.corners.is_empty()
        || !plate.bends.is_empty()
    {
        return Err(unsupported());
    }
    let zero = |mm: &f64| *mm == 0.0;
    let leg = |mm: &f64| *mm > 0.0;
    let (shape, length_mm, depth_mm) = match plate.contour_points_mm.as_slice() {
        [[ax, ay, az], [bx, by, bz], [cx, cy, cz]]
            if zero(ax)
                && zero(ay)
                && zero(az)
                && zero(by)
                && zero(bz)
                && zero(cx)
                && zero(cz)
                && leg(bx)
                && leg(cy) =>
        {
            (RibShape::Triangle, *bx, *cy)
        }
        [[ax, ay, az], [bx, by, bz], [cx, cy, cz], [dx, dy, dz]]
            if zero(ax)
                && zero(ay)
                && zero(az)
                && zero(by)
                && zero(bz)
                && zero(cz)
                && zero(dz)
                && zero(dx)
                && cx == bx
                && dy == cy
                && leg(bx)
                && leg(cy) =>
        {
            (RibShape::Rectangle, *bx, *cy)
        }
        _ => return Err(unsupported()),
    };
    Ok((shape, length_mm, depth_mm))
}

/// One typed edit through a rib record, or through the sides record of a joint. A leg or the
/// shape the request does not name keeps the value each rib stores.
#[derive(Debug, Clone, PartialEq)]
pub struct EditRib {
    /// The rib record, or the sides record of a two-sided joint.
    pub target_id: ElementId,
    /// New length along the plate's X in millimetres.
    pub length_mm: Option<f64>,
    /// New depth along the plate's Y in millimetres.
    pub depth_mm: Option<f64>,
    /// New outline.
    pub shape: Option<RibShape>,
}

impl EditRib {
    /// Admits the arguments before consulting project state.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        for (field, value) in [("length_mm", self.length_mm), ("depth_mm", self.depth_mm)] {
            if let Some(value) = value
                && !(value > 0.0 && value <= PLATE_SIZE_CAP_MM)
            {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    field,
                    "a rib leg is a positive millimetre size within the plate size cap",
                ));
            }
        }
        if self.length_mm.is_none() && self.depth_mm.is_none() && self.shape.is_none() {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "changes",
                "give a length, a depth or a shape",
            ));
        }
        Ok(())
    }

    /// Versioned, length-prefixed fingerprint of the request, as the commands of
    /// `steel::model::command` write theirs.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"edit-rib:v1:");
        bytes.extend_from_slice(self.target_id.to_string().as_bytes());
        for value in [self.length_mm, self.depth_mm] {
            match value {
                Some(value) => {
                    bytes.push(b'#');
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                None => bytes.push(b'-'),
            }
        }
        bytes.extend_from_slice(self.shape.map_or("-", RibShape::token).as_bytes());
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(
                ErrorCode::InvalidArgument,
                "fingerprint",
                "the content fingerprint could not be computed",
            )
        })
    }
}

/// One rib of a head, read back from its plate.
#[derive(Debug, Clone, PartialEq)]
pub struct RibView {
    /// The rib record: the stable identity of the rib.
    pub id: ElementId,
    /// The end plate record that owns it.
    pub owner: ElementId,
    /// The driven plate.
    pub plate: ElementId,
    /// The weld from the owner's beam to the plate.
    pub weld: ElementId,
    /// The outline the plate stores.
    pub shape: RibShape,
    /// Its leg along the plate's X, in millimetres.
    pub length_mm: f64,
    /// Its leg along the plate's Y, in millimetres.
    pub depth_mm: f64,
}

/// Result of `edit_rib`.
#[derive(Debug, Clone, PartialEq)]
pub struct RibChange {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The revision that holds the result.
    pub revision: session::pipeline::RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
    /// The ribs of the resulting head, in identity order.
    pub ribs: Vec<RibView>,
}

/// The pinned head an owner edit reads: its records, prims, welds and evaluated parts.
struct Head {
    prims: Vec<Prim>,
    records: Vec<Record>,
    decoded: Decoded,
    plates: Vec<PlateRecord>,
    members: Vec<MemberRecord>,
    welds: Vec<crate::weld::WeldView>,
}

impl Head {
    fn open(request: &OpenRequest, prims: Vec<Prim>, c: &Control) -> Result<Self, Refusal> {
        let mut reader = Reader::default();
        let opened = reader.open(request.clone(), c)?;
        let decoded = decode(&reader, &opened, c)?;
        let (plates, members) = evaluate_decoded(&decoded)?;
        Ok(Self {
            records: beamcraft_layer_engine::authored::record::read_records(&prims)?,
            prims,
            decoded,
            plates,
            members,
            welds: crate::weld::welds_of(request, c)?,
        })
    }

    /// Read geometry independently of whether a fresh owner edit is permitted.
    fn rib_views(&self) -> Result<Vec<RibView>, Refusal> {
        let mut ribs = Vec::new();
        for record in &self.records {
            let RecordPayload::Rib(rib) = record.payload else {
                continue;
            };
            let Some(PartRecord::Plate(stored)) =
                PartRecord::find(&self.plates, &self.members, rib.plate)
            else {
                return Err(Refusal::new(
                    ErrorCode::UnsupportedGeometry,
                    "the bound rib is not a plate the engine evaluates",
                ));
            };
            let (shape, length_mm, depth_mm) = of_plate(&stored.authored)?;
            ribs.push(RibView {
                id: record.id,
                owner: rib.owner,
                plate: rib.plate,
                weld: rib.weld,
                shape,
                length_mm,
                depth_mm,
            });
        }
        Ok(ribs)
    }

    fn prim(&self, id: ElementId) -> Result<&Prim, Refusal> {
        let id = id.to_string();
        self.prims
            .iter()
            .find(|p| p.element_id.as_deref() == Some(id.as_str()))
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "rib role does not exist"))
    }
}

/// One rib resolved against the head, with the facts a binding or an edit needs.
struct Bound {
    /// The beam of its owner's end plate, the main part of its weld.
    beam: ElementId,
    /// Its plate as it is stored.
    plate: PlateRecord,
    /// The properties of its weld.
    spec: WeldSpec,
    /// The authored line of its weld.
    geometry: WeldGeometry,
    /// The outline the plate stores.
    shape: RibShape,
    /// Its leg along the plate's X, in millimetres.
    length_mm: f64,
    /// Its leg along the plate's Y, in millimetres.
    depth_mm: f64,
}

/// Resolves one rib record on the head: its owner's joint through the end plate's own role-state
/// check, then the plate and the one weld that joins it. The footprint is what an edit reads.
fn bound(head: &Head, _record: ElementId, rib: Rib) -> Result<(Bound, Footprint), Refusal> {
    let unsupported = || {
        Refusal::new(
            ErrorCode::InvalidArgument,
            "a rib is one plain plate joined to its end plate's beam by one fillet weld on its \
             contact line, in the joint's workshop assembly",
        )
    };
    let owner = head.records.iter().find(|r| r.id == rib.owner);
    let Some(Record {
        payload: RecordPayload::EndPlate(ep),
        ..
    }) = owner
    else {
        return Err(Refusal::new(
            ErrorCode::NotFound,
            "the rib's owner is not a bound end plate",
        ));
    };
    let mut reads = crate::record::end_plate_reads(&head.prims, *ep, rib.owner)?;
    let part_of = |id: ElementId| {
        head.prim(id).ok().map_or(&[][..], |p| {
            p.relationships
                .iter()
                .find(|r| r.name == "bim:partOf")
                .map_or(&[][..], |r| r.targets.as_slice())
        })
    };
    let touching: Vec<_> = head
        .welds
        .iter()
        .filter(|w| [w.main, w.secondary].contains(&rib.plate))
        .collect();
    let [weld] = touching.as_slice() else {
        return Err(unsupported());
    };
    let Some(line) = weld.line.as_ref() else {
        return Err(unsupported());
    };
    if rib.plate == ep.plate
        || rib.weld == ep.weld
        || weld.id != rib.weld
        || weld.main != ep.beam
        || weld.spec.location != WeldLocation::Workshop
        || weld.spec.groove.is_some()
        || !matches!(line.geometry.line, WeldLine::Contact)
        || line.runs.is_empty()
        || part_of(rib.plate) != part_of(ep.beam)
    {
        return Err(unsupported());
    }
    for id in [rib.plate, rib.weld] {
        if property(head.prim(id)?, beamcraft_layer_engine::authored::MARK_BASIS).is_some() {
            return Err(Refusal::new(
                ErrorCode::DependencyConflict,
                "an approved numbering covers the rib; a fresh owner edit is refused",
            ));
        }
    }
    let Some(PartRecord::Plate(stored)) = PartRecord::find(&head.plates, &head.members, rib.plate)
    else {
        return Err(Refusal::new(
            ErrorCode::UnsupportedGeometry,
            "the bound rib is not a plate the engine evaluates",
        ));
    };
    // A rib binding and its later owner edit must both require a per-plate definition.
    if head.decoded.instances.group_size(rib.plate)? > 1 {
        return Err(CommandError::new(
            ErrorCode::DependencyConflict,
            "target_id",
            "the rib plate shares an instance definition; an owner edit is per plate",
        )
        .into());
    }
    let (shape, length_mm, depth_mm) = of_plate(&stored.authored)?;
    let mut entries = Vec::new();
    for id in [rib.plate, rib.weld] {
        for group in [
            Group::Lifecycle,
            Group::ShapeInputs,
            Group::Relationship,
            Group::Mark,
        ] {
            entries.push(Entry {
                target: Target::Element(id),
                group,
            });
        }
    }
    reads = reads.union(Footprint::from_entries(&entries, &[])?)?;
    Ok((
        Bound {
            beam: ep.beam,
            plate: *stored,
            spec: weld.spec,
            geometry: line.geometry.clone(),
            shape,
            length_mm,
            depth_mm,
        },
        reads,
    ))
}

/// The footprint a rib binding reads on the pinned head, after the role-state checks an edit
/// makes.
pub(crate) fn rib_reads(
    request: &OpenRequest,
    prims: &[Prim],
    rib: Rib,
    record: ElementId,
) -> Result<Footprint, Refusal> {
    let head = Head::open(request, prims.to_vec(), &control())?;
    bound(&head, record, rib).map(|(_, reads)| reads)
}

/// Below this dot product two unit directions point opposite ways.
const OPPOSITE: f64 = -1.0 + 1e-6;

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The unit direction from the straight axis through `origin` along unit `axis` to a point,
/// taken across the axis; zero for a point on the axis.
fn across(origin: [f64; 3], axis: [f64; 3], point: [f64; 3]) -> [f64; 3] {
    let offset = [
        point[0] - origin[0],
        point[1] - origin[1],
        point[2] - origin[2],
    ];
    let along = dot(offset, axis);
    let across = [
        offset[0] - along * axis[0],
        offset[1] - along * axis[1],
        offset[2] - along * axis[2],
    ];
    let length = dot(across, across).sqrt();
    if length > 0.0 {
        across.map(|c| c / length)
    } else {
        [0.0; 3]
    }
}

/// Whether two points lie on opposite faces of one straight axis: their directions from the
/// axis, taken across it, point opposite ways. The same face, a face at right angles and a
/// point on the axis itself are no pair of sides.
fn apart(origin: [f64; 3], axis: [f64; 3], first: [f64; 3], second: [f64; 3]) -> bool {
    dot(across(origin, axis, first), across(origin, axis, second)) < OPPOSITE
}

/// Whether two end plates sit on opposite faces of their column: seen from the column axis,
/// the two plates lie in opposite directions. A plate on the same face, one on a face at right
/// angles, a plate centred on the axis and a bent column are no pair of sides.
pub(crate) fn opposite_faces(
    request: &OpenRequest,
    first: EndPlate,
    second: EndPlate,
) -> Result<bool, Refusal> {
    let mut reader = Reader::default();
    let opened = reader.open(request.clone(), &control())?;
    let decoded = decode(&reader, &opened, &control())?;
    let (plates, members) = evaluate_decoded(&decoded)?;
    let Some(PartRecord::Member(column)) = PartRecord::find(&plates, &members, first.column) else {
        return Ok(false);
    };
    let [start, end] = column.authored.axis_points_mm.as_slice() else {
        return Ok(false);
    };
    let frame = &column.authored.placement;
    let origin = placement_to_world(frame, *start);
    let axis = placement_to_world(frame, *end);
    let axis = [
        axis[0] - origin[0],
        axis[1] - origin[1],
        axis[2] - origin[2],
    ];
    let length = dot(axis, axis).sqrt();
    if length == 0.0 {
        return Ok(false);
    }
    let axis = axis.map(|c| c / length);
    // The world centre of the box around one end plate.
    let centre = |ep: EndPlate| -> Result<[f64; 3], Refusal> {
        let Some(PartRecord::Plate(plate)) = PartRecord::find(&plates, &members, ep.plate) else {
            return Err(Refusal::new(
                ErrorCode::UnsupportedGeometry,
                "an end plate is a plate the engine evaluates",
            ));
        };
        let mut low = [f64::MAX; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for point in &plate.authored.contour_points_mm {
            for ((low, high), value) in low.iter_mut().zip(high.iter_mut()).zip(point) {
                *low = low.min(*value);
                *high = high.max(*value);
            }
        }
        let mut centre = [0.0f64; 3];
        for (centre, (low, high)) in centre.iter_mut().zip(low.iter().zip(high.iter())) {
            *centre = (low + high) / 2.0;
        }
        Ok(placement_to_world(&plate.authored.placement, centre))
    };
    Ok(apart(origin, axis, centre(first)?, centre(second)?))
}

/// The footprint a sides record reads: both of its end plates through their own role-state
/// check, on opposite faces of one column.
pub(crate) fn sides_reads(
    request: &OpenRequest,
    prims: &[Prim],
    records: &[Record],
    sides: Sides,
    record: ElementId,
) -> Result<Footprint, Refusal> {
    let end_plate = |owner: ElementId| {
        records
            .iter()
            .find(|r| r.id == owner)
            .and_then(|r| match r.payload {
                RecordPayload::EndPlate(ep) => Some(ep),
                _ => None,
            })
            .ok_or_else(|| {
                Refusal::new(
                    ErrorCode::NotFound,
                    "a side of a joint is a bound end plate",
                )
            })
    };
    let (first, second) = (end_plate(sides.first)?, end_plate(sides.second)?);
    if first.column != second.column {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "the two sides of a joint share one column",
        ));
    }
    if !opposite_faces(request, first, second)? {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "the two sides of a joint sit on opposite faces of their column",
        ));
    }
    let taken = records.iter().any(|r| {
        r.id != record
            && matches!(r.payload, RecordPayload::Sides(other) if [other.first, other.second]
                .into_iter()
                .any(|side| [sides.first, sides.second].contains(&side)))
    });
    if taken {
        return Err(Refusal::new(
            ErrorCode::DependencyConflict,
            "an end plate has one other side",
        ));
    }
    Ok(crate::record::end_plate_reads(prims, first, sides.first)?
        .union(crate::record::end_plate_reads(prims, second, sides.second)?)?)
}

/// The ribs of one already verified revision, in identity order, each read back from its plate.
pub fn ribs_revision(
    revision: &beamcraft_host::revision::Revision,
) -> Result<Vec<RibView>, Refusal> {
    let head = Head::open(
        &open_base(&base_of(revision)?)?,
        read_prims(revision)?,
        &control(),
    )?;
    head.rib_views()
}

/// The prims of one already verified revision.
fn read_prims(revision: &beamcraft_host::revision::Revision) -> Result<Vec<Prim>, Refusal> {
    let mut reader = Reader::default();
    let opened = reader.open(open_base(&base_of(revision)?)?, &control())?;
    crate::assembly::read_prims(&reader, &opened.context, &control())
}

/// Edits the rib a record names, or the rib of each side of a joint, and publishes the next
/// revision as one atomic edit and one undo unit, or replays the operation.
///
/// Steps, each failing closed: admit the request; open and verify the head; resolve the target
/// on the pinned base; decide replay from the host ledger and the recorded request; resolve each
/// rib through its owner's role state; rewrite its contour and body; let the welds follow their
/// contact lines; author through the owner; check the layer engine's writes against the declared
/// footprint; commit with the strict verifier.
pub fn edit_rib(
    store: &RevisionStore,
    context: &RibContext,
    command: &EditRib,
    hook: &mut dyn CommitHook,
) -> Result<RibChange, Refusal> {
    edit_on(store, context, command, hook, None)
}

/// The catalog edits only a single rib of the displayed owner, never a sides record.
pub(crate) fn edit_on(
    store: &RevisionStore,
    context: &RibContext,
    command: &EditRib,
    hook: &mut dyn CommitHook,
    displayed: Option<(ContentDigest, ElementId)>,
) -> Result<RibChange, Refusal> {
    command.validate_arguments()?;
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    if let Some((manifest, _)) = displayed
        && head.as_ref().map(|r| r.info().manifest_digest()) != Some(manifest)
    {
        return Err(Refusal::new(
            ErrorCode::BaseRevisionMismatch,
            "the displayed model changed; reload the rib",
        ));
    }
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let mut reader = Reader::default();
    let opened = reader.open(base_request.clone(), &control)?;
    let model = Head::open(
        &base_request,
        crate::assembly::read_prims(&reader, &opened.context, &control)?,
        &control,
    )?;
    if let Some((_, owner)) = displayed
        && !model.records.iter().any(|record| {
            record.id == command.target_id
                && matches!(record.payload, RecordPayload::Rib(rib) if rib.owner == owner)
        })
    {
        return Err(Refusal::invalid("select a rib bound to this end plate"));
    }
    // The target is one rib, or the rib of each side of a joint.
    let ribs: Vec<(ElementId, Rib)> = match model.records.iter().find(|r| r.id == command.target_id)
    {
        Some(Record {
            id,
            payload: RecordPayload::Rib(rib),
            ..
        }) => vec![(*id, *rib)],
        Some(Record {
            payload: RecordPayload::Sides(sides),
            ..
        }) => [sides.first, sides.second]
            .into_iter()
            .map(|owner| {
                model
                    .records
                    .iter()
                    .find_map(|r| match r.payload {
                        RecordPayload::Rib(rib) if rib.owner == owner => Some((r.id, rib)),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        Refusal::new(
                            ErrorCode::InvalidArgument,
                            "each side of the joint needs exactly one bound rib",
                        )
                    })
            })
            .collect::<Result<_, _>>()?,
        _ => {
            return Err(Refusal::new(
                ErrorCode::NotFound,
                "no rib or sides record of this identity is in the head revision",
            ));
        }
    };
    let fingerprint = command.content_fingerprint()?;
    let op_host = host_uuid(&context.op_id.to_string())?;
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        digest_of(b"the accepted request is decided from the operation's revision")
    })?;
    // The recorded answer is the original request: a retry that repeats it replays, and the
    // same operation id with another content refuses.
    if let PriorOp::Accepted { .. } = prior {
        let accepted = crate::command_evidence::accepted(store, &op_host)?
            .is_some_and(|(evidence, _)| evidence.fingerprint == fingerprint);
        if !accepted {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        return Ok(RibChange {
            replayed: true,
            revision: replay_summary(&head, recorded)?,
            footprint: None,
            changed_layers: Vec::new(),
            ribs: model.rib_views()?,
        });
    }
    let materials = material_lookup(&model.decoded.definitions);
    let profiles = profile_lookup(&model.decoded.definitions);
    let mut footprint = Footprint::default();
    let mut changes = Vec::new();
    let mut patched = Vec::new();
    // Validate the reply from the pinned head and the proposed plate records before
    // publishing. A committed edit must not fail while reconstructing its reply.
    let mut resulting_ribs = model.rib_views()?;
    for (record, rib) in ribs {
        let (bound, reads) = bound(&model, record, rib)?;
        footprint = footprint.union(reads)?;
        let shape = command.shape.unwrap_or(bound.shape);
        let length_mm = command.length_mm.unwrap_or(bound.length_mm);
        let depth_mm = command.depth_mm.unwrap_or(bound.depth_mm);
        if (shape, length_mm, depth_mm) == (bound.shape, bound.length_mm, bound.depth_mm) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "changes",
                "the edit changes nothing",
            )
            .into());
        }
        let patch = ElementPatch {
            plate: PlatePatch {
                contour_points_mm: Some(shape.contour(length_mm, depth_mm)),
                ..Default::default()
            },
            ..Default::default()
        };
        let next = PartRecord::Plate(Box::new(bound.plate))
            .patched(&patch, true, &materials, &profiles)?;
        // The rib must still meet its beam: a contour the weld has no line on writes nothing.
        let mut bodies =
            crate::weld::PartBodies::of_decoded(&model.decoded, &[bound.beam, rib.plate])?;
        bodies.replace(&next)?;
        if bodies
            .line(bound.beam, rib.plate, &bound.spec, &bound.geometry)?
            .followed()
            .is_empty()
        {
            return Err(Refusal::new(
                ErrorCode::DependencyConflict,
                "the rib would no longer meet its beam",
            ));
        }
        let definition = model.decoded.instances.definition(rib.plate)?.to_string();
        let PartRecord::Plate(plate) = &next else {
            return Err(integrity("a patched plate read back as another kind"));
        };
        let plate: &PlateRecord = plate;
        let (shape, length_mm, depth_mm) = of_plate(&plate.authored)?;
        let view = resulting_ribs
            .iter_mut()
            .find(|view| view.id == record)
            .ok_or_else(|| integrity("the edited rib has no readback view"))?;
        view.shape = shape;
        view.length_mm = length_mm;
        view.depth_mm = depth_mm;
        changes.push(steel_layer::contour(
            definition,
            plate.authored.contour_points_mm.clone(),
        ));
        changes.push(part_mesh_change(plate)?);
        footprint = footprint.union(Footprint::for_update(
            rib.plate, false, false, true, false, None,
        )?)?;
        patched.push(next);
    }
    // The welds over the edited plates follow their contact lines in the same transaction
    // (A15). No placement changed, so a line given by points stays where it is.
    let Some(moved) = patched.first() else {
        return Err(integrity("a rib edit names no plate"));
    };
    let edited: Vec<&PartRecord> = patched.iter().collect();
    let pose = moved.placement();
    let followed = crate::weld::follow_edited_parts(
        &base_request,
        &control,
        &edited,
        moved.id(),
        [&pose, &pose],
        false,
        context.op_id,
    )?;
    changes.extend(followed.changes);
    footprint = footprint.union(followed.footprint)?;
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let prepared = author.prepare_layout(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes,
        },
        &control,
        Some(command.target_id),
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
    Ok(RibChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        ribs: resulting_ribs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use beamcraft_model::command::Placement;

    const ID: &str = "019a7bf0-0000-7000-8000-000000966f01";

    /// A flat 12 mm plate with the given contour and nothing else on it.
    fn plate(contour_points_mm: Vec<[f64; 3]>) -> AuthoredPlate {
        AuthoredPlate {
            id: ElementId::parse(ID).expect("a UUIDv7"),
            name: "H1".to_owned(),
            class: 0,
            contour_points_mm,
            thickness_mm: 12.0,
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
    fn a_rib_is_read_from_its_contour_and_no_other_plate_is_one() {
        let triangle = RibShape::Triangle.contour(650.0, 300.0);
        let rectangle = RibShape::Rectangle.contour(650.0, 300.0);
        assert_eq!(
            triangle,
            [[0.0, 0.0, 0.0], [650.0, 0.0, 0.0], [0.0, 300.0, 0.0]]
        );
        assert_eq!(
            rectangle,
            [
                [0.0, 0.0, 0.0],
                [650.0, 0.0, 0.0],
                [650.0, 300.0, 0.0],
                [0.0, 300.0, 0.0]
            ]
        );
        for (shape, contour) in [
            (RibShape::Triangle, triangle),
            (RibShape::Rectangle, rectangle.clone()),
        ] {
            assert_eq!(of_plate(&plate(contour)), Ok((shape, 650.0, 300.0)));
            assert_eq!(RibShape::of_token(shape.token()), Some(shape));
        }
        assert_eq!(RibShape::of_token("haunch"), None);
        let refused = of_plate(&plate(vec![
            [0.0, 0.0, 0.0],
            [0.0, 300.0, 0.0],
            [650.0, 0.0, 0.0],
        ]))
        .expect_err("a triangle listed clockwise");
        assert_eq!(
            (refused.code, refused.field),
            (ErrorCode::UnsupportedGeometry, "contour_points_mm")
        );
        for contour in [
            // Away from the plate origin.
            vec![[10.0, 0.0, 0.0], [660.0, 0.0, 0.0], [10.0, 300.0, 0.0]],
            // Out of the plate plane.
            vec![[0.0, 0.0, 5.0], [650.0, 0.0, 5.0], [0.0, 300.0, 5.0]],
            // Without a leg.
            vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 300.0, 0.0]],
            // Fourth corner does not complete the axis-aligned rectangle.
            vec![
                [0.0, 0.0, 0.0],
                [650.0, 0.0, 0.0],
                [650.0, 300.0, 0.0],
                [50.0, 300.0, 0.0],
            ],
            vec![
                [0.0, 0.0, 0.0],
                [650.0, 0.0, 0.0],
                [650.0, 300.0, 0.0],
                [0.0, 250.0, 0.0],
            ],
        ] {
            assert_eq!(of_plate(&plate(contour)), Err(refused));
        }
        let mut holed = plate(rectangle);
        holed.holes_mm.push(vec![
            [100.0, 100.0],
            [110.0, 100.0],
            [110.0, 110.0],
            [100.0, 110.0],
        ]);
        assert_eq!(of_plate(&holed), Err(refused));
    }

    #[test]
    fn a_rib_edit_admits_positive_bounded_legs_and_needs_one_change() {
        let mut command = EditRib {
            target_id: ElementId::parse(ID).expect("a UUIDv7"),
            length_mm: Some(650.0),
            depth_mm: None,
            shape: None,
        };
        assert!(command.validate_arguments().is_ok());
        for leg in [0.0, -1.0, f64::NAN, f64::INFINITY, PLATE_SIZE_CAP_MM + 1.0] {
            command.depth_mm = Some(leg);
            assert_eq!(
                command.validate_arguments().expect_err("no leg").field,
                "depth_mm"
            );
        }
        command.length_mm = None;
        command.depth_mm = None;
        assert_eq!(
            command.validate_arguments().expect_err("no change").field,
            "changes"
        );
    }

    #[test]
    fn two_sides_are_opposite_faces_of_the_axis_and_nothing_else_is() {
        let (origin, up) = ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        // Opposite faces of a vertical column, whatever the height of each plate.
        assert!(apart(origin, up, [0.0, 156.0, 500.0], [0.0, -150.0, 900.0]));
        assert!(apart(origin, up, [150.0, 0.0, 500.0], [-156.0, 0.0, 500.0]));
        // The same face again, the same plate, and a face at right angles.
        assert!(!apart(origin, up, [0.0, 156.0, 500.0], [0.0, 162.0, 780.0]));
        assert!(!apart(origin, up, [0.0, 156.0, 500.0], [0.0, 156.0, 500.0]));
        assert!(!apart(origin, up, [0.0, 156.0, 500.0], [156.0, 0.0, 500.0]));
        // A plate centred on the axis has no face.
        assert!(!apart(origin, up, [0.0, 0.0, 500.0], [0.0, -150.0, 500.0]));
        // A tilted axis is met across itself, not along world Z.
        let (origin, tilted) = ([10.0, 0.0, 0.0], [0.6, 0.8, 0.0]);
        let across_axis = [-0.8, 0.6, 0.0];
        let side = |along: f64, face: f64| {
            [
                origin[0] + along * tilted[0] + face * across_axis[0],
                origin[1] + along * tilted[1] + face * across_axis[1],
                origin[2] + along * tilted[2] + face * across_axis[2],
            ]
        };
        assert!(apart(origin, tilted, side(5.0, 100.0), side(-5.0, -100.0)));
        assert!(!apart(origin, tilted, side(5.0, 100.0), side(-5.0, 100.0)));
    }
}
