// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Owner edits of a built-in end plate's extensions (issue 965).
//!
//! [`update_end_plate_extensions`] changes how far an `end_plate_v1` plate reaches beyond its
//! beam, above and below, and writes one revision through the owner: the plate's contour, its
//! owner's drilling re-placed on the new outline, the regenerated holes of plate and column, and
//! the workshop weld's contact line. The plate keeps its width and thickness. Nothing else of
//! the joint changes, and the ownership guard of the layer engine admits exactly that set.
//!
//! The drilling keeps the stored pitch and the end offsets from the plate's edges. The stations
//! are solved again from the new edges, and rows are added or removed only when the new length
//! fits that pitch and those offsets exactly; any other length is refused with nothing written.
//! No rule of a design product is reproduced here.
//!
//! A solve ([`solve_end_plate_extensions`]) decides the same edit against one verified head and
//! writes nothing: a preview, never a promise, because the commit decides again on its own base.

use crate::CommandContext;
use crate::bolt::redrill_reshaped;
use crate::plate::{check_footprint, decode, evaluate_decoded, prior_op_with, replay_summary};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::footprint::Footprint;
use beamcraft_engine::solid::rotate_vector;
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionStore};
use beamcraft_layer_engine::Reader;
use beamcraft_layer_engine::authored::{Change, Prepare, schema_identity};
use beamcraft_model::command::CommandError;
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};
use beamcraft_model::limits::MAX_BOLT_GROUP_SIZE;
use beamcraft_model::record::{EndPlate, RecordPayload};
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, control, digest_of, host_uuid, integrity, load_base, open_base,
    summarize,
};
use std::collections::BTreeMap;
use steel::engine::part::PartRecord;
use steel::engine::transaction::PriorOp;
use steel::engine::transform::{placement_to_local, placement_to_world};
use steel::layer as steel_layer;
use steel::model::command::BoltSpacing;

/// The largest extension this slice accepts, in millimetres.
const MAX_EXTENSION_MM: f64 = 1_000_000.;
/// Two lengths this close are the same length, in millimetres.
const FIT_MM: f64 = 1e-6;

/// The typed request: an `end_plate_v1` owner and the two extensions of its plate.
#[derive(Debug, Clone, PartialEq)]
pub struct EndPlateExtensions {
    /// The `end_plate_v1` record that owns the plate.
    pub owner: ElementId,
    /// From the beam's highest geometry to the plate's top edge, in millimetres.
    pub above_mm: f64,
    /// From the plate's bottom edge to the beam's lowest geometry, in millimetres.
    pub below_mm: f64,
}

impl EndPlateExtensions {
    /// Admits the request: two finite extensions of 0 to a million millimetres.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        for (field, value) in [
            ("extension_above_mm", self.above_mm),
            ("extension_below_mm", self.below_mm),
        ] {
            if !value.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    field,
                    "the extension is a finite number of millimetres",
                ));
            }
            if !(0.0..=MAX_EXTENSION_MM).contains(&value) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    field,
                    "the extension is 0 to 1000000 millimetres",
                ));
            }
        }
        Ok(())
    }

    /// SHA-256 of a versioned encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(b"BeamCraft/EndPlateExtensions/v1\0");
        bytes.extend_from_slice(self.owner.as_bytes());
        bytes.extend_from_slice(&self.above_mm.to_bits().to_le_bytes());
        bytes.extend_from_slice(&self.below_mm.to_bits().to_le_bytes());
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
        })
    }
}

/// What an extension edit would write, decided on one verified head and not written.
#[derive(Debug, Clone, PartialEq)]
pub struct EndPlateExtensionsSolved {
    /// The plate's contour after the edit, in plate-local millimetres.
    pub contour_points_mm: Vec<[f64; 3]>,
    /// The plate's long dimension after the edit, in millimetres.
    pub length_mm: f64,
    /// Stations along the row after the edit.
    pub stations: usize,
    /// The stored pitch every station interval keeps; `None` when the group has one station.
    pub pitch_mm: Option<f64>,
    /// The end offsets from the plate's edges that are kept: below, above.
    pub end_offsets_mm: [f64; 2],
    /// The holes the edit generates in the plate.
    pub plate_holes: usize,
    /// The holes the edit generates in the column.
    pub member_holes: usize,
}

/// Result of [`update_end_plate_extensions`].
#[derive(Debug, Clone, PartialEq)]
pub struct EndPlateExtensionsChange {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
    /// What was written; `None` for a replay, whose result is read from the model.
    pub solved: Option<EndPlateExtensionsSolved>,
}

fn unsupported(message: &'static str) -> Refusal {
    Refusal::new(ErrorCode::UnsupportedGeometry, message)
}

/// The `end_plate_v1` record `owner` names on the pinned base, with the prims of its roles.
fn bound(
    base_request: &beamcraft_layer_engine::OpenRequest,
    control: &beamcraft_layer_engine::Control,
    owner: ElementId,
) -> Result<(EndPlate, Vec<beamcraft_layer_engine::Prim>), Refusal> {
    let mut reader = Reader::default();
    let opened = reader.open(base_request.clone(), control)?;
    let prims = crate::assembly::read_prims(&reader, &opened.context, control)?;
    for record in beamcraft_layer_engine::authored::record::read_records(&prims)? {
        if record.id == owner
            && let RecordPayload::EndPlate(end_plate) = record.payload
        {
            return Ok((end_plate, prims));
        }
    }
    Err(Refusal::new(
        ErrorCode::NotFound,
        "no end plate record has this identity",
    ))
}

/// The axis-aligned rectangle of a four-point contour in its own plane: its low and high
/// corners. `None` for any other contour.
fn rectangle(contour: &[[f64; 3]]) -> Option<[[f64; 2]; 2]> {
    let [a, b, c, d] = contour else {
        return None;
    };
    let (mut u0, mut u1, mut v0, mut v1) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for [u, v, z] in [a, b, c, d] {
        if *z != 0.0 {
            return None;
        }
        u0 = u0.min(*u);
        u1 = u1.max(*u);
        v0 = v0.min(*v);
        v1 = v1.max(*v);
    }
    if u1 <= u0 || v1 <= v0 {
        return None;
    }
    [[u0, v0], [u1, v0], [u1, v1], [u0, v1]]
        .iter()
        .all(|corner| {
            [a, b, c, d].iter().any(|point| {
                let [u, v, _] = **point;
                [u, v] == *corner
            })
        })
        .then_some([[u0, v0], [u1, v1]])
}

/// The stations a row of the stored `pitch` takes on `span` millimetres between its two end
/// offsets. Only a whole number of intervals: any other span would need an invented row, and
/// the count stays within what a group may hold.
fn stations(span_mm: f64, pitch_mm: Option<f64>) -> Result<usize, Refusal> {
    let invented = || {
        Refusal::new(
            ErrorCode::InvalidArgument,
            "the new plate length does not fit the stored pitch and end offsets: rows would be invented",
        )
    };
    if !span_mm.is_finite() || span_mm < -FIT_MM {
        return Err(invented());
    }
    let Some(pitch) = pitch_mm else {
        return Ok(1);
    };
    // A zero, negative or non-finite pitch divides no span into rows.
    if !pitch.is_finite() || pitch <= 0.0 {
        return Err(invented());
    }
    let exact = span_mm / pitch;
    let whole = exact.round();
    if whole + 1.0 > MAX_BOLT_GROUP_SIZE as f64 || (exact - whole).abs() * pitch > FIT_MM {
        return Err(invented());
    }
    Ok(whole as usize + 1)
}

/// Decides one extension edit against the pinned base: what it would write, the changes and
/// the footprint. Both the solve and the commit run this; they differ in writing only. `prims`
/// are the pinned base's, already read to resolve the owner.
fn plan(
    base_request: &beamcraft_layer_engine::OpenRequest,
    control: &beamcraft_layer_engine::Control,
    op_id: OpId,
    request: &EndPlateExtensions,
    end_plate: EndPlate,
    prims: &[beamcraft_layer_engine::Prim],
    dependencies: Footprint,
) -> Result<(EndPlateExtensionsSolved, Vec<Change>, Footprint), Refusal> {
    let mut reader = Reader::default();
    let opened = reader.open(base_request.clone(), control)?;
    let decoded = decode(&reader, &opened, control)?;
    let (plates, members) = evaluate_decoded(&decoded)?;
    let definition = decoded.instances.definition(end_plate.plate)?;
    if definition != end_plate.plate {
        return Err(unsupported(
            "a plate that shares its definition with another element",
        ));
    }
    let plate = match PartRecord::find(&plates, &members, end_plate.plate) {
        Some(PartRecord::Plate(plate)) => plate,
        _ => {
            return Err(Refusal::new(
                ErrorCode::NotFound,
                "end plate role does not exist",
            ));
        }
    };
    let beam = match PartRecord::find(&plates, &members, end_plate.beam) {
        Some(PartRecord::Member(beam)) => beam,
        _ => {
            return Err(Refusal::new(
                ErrorCode::NotFound,
                "end plate role does not exist",
            ));
        }
    };
    let authored = &plate.authored;
    if !authored.corners.is_empty() || !authored.bends.is_empty() || !authored.cuts.is_empty() {
        return Err(unsupported(
            "this slice resizes a plate with four sharp corners, no bend and no cut",
        ));
    }
    if authored
        .hole_records
        .iter()
        .any(|record| record.owner != Some(end_plate.group))
    {
        return Err(unsupported(
            "this slice resizes a plate whose holes all belong to its owner's group",
        ));
    }
    let Some([[_, v0], [_, v1]]) = rectangle(&authored.contour_points_mm) else {
        return Err(unsupported(
            "this slice resizes an axis-aligned rectangular plate",
        ));
    };

    // The beam's reach along the plate's long axis, measured on its stored body.
    let mut beam_low = f64::INFINITY;
    let mut beam_high = f64::NEG_INFINITY;
    for &[x, y, z] in beam.body.solid.vertices() {
        let world = placement_to_world(&beam.authored.placement, [x, y, z]);
        let [_, v, _] = placement_to_local(&authored.placement, world);
        beam_low = beam_low.min(v);
        beam_high = beam_high.max(v);
    }
    if !beam_low.is_finite() || !beam_high.is_finite() {
        return Err(unsupported("a beam without a stored body"));
    }
    // The beam is square to the plate: its axis is the plate's normal.
    let [first, last]: [&[f64; 3]; 2] = match beam.authored.axis_points_mm.as_slice() {
        [first, last] => [first, last],
        _ => return Err(unsupported("a beam of one straight span")),
    };
    let [sx, sy, sz] = placement_to_world(&beam.authored.placement, *first);
    let [ex, ey, ez] = placement_to_world(&beam.authored.placement, *last);
    let axis = [ex - sx, ey - sy, ez - sz];
    let normal = rotate_vector([0., 0., 1.], authored.placement.orientation_xyzw);
    let reach = axis.iter().map(|a| a * a).sum::<f64>().sqrt();
    let along = axis.iter().zip(normal).map(|(a, n)| a * n).sum::<f64>();
    if reach <= 0.0 || along.abs() < reach * (1. - 1e-9) {
        return Err(unsupported("a beam that meets its end plate square"));
    }
    if beam_low < v0 - FIT_MM || beam_high > v1 + FIT_MM {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "the beam extends beyond the plate",
        ));
    }
    if (v1 - beam_high - request.above_mm).abs() <= FIT_MM
        && (beam_low - v0 - request.below_mm).abs() <= FIT_MM
    {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "changes",
            "the extensions equal the stored ones",
        )
        .into());
    }
    let new_v1 = beam_high + request.above_mm;
    let new_v0 = beam_low - request.below_mm;
    let contour: Vec<[f64; 3]> = authored
        .contour_points_mm
        .iter()
        .map(|point| {
            let [u, v, _] = *point;
            [u, if v == v0 { new_v0 } else { new_v1 }, 0.]
        })
        .collect();

    // The stored row: it runs up the plate's long axis at equal intervals.
    let group = crate::bolt::records_of(prims)?
        .2
        .into_iter()
        .find(|group| group.id == end_plate.group)
        .ok_or_else(|| integrity("end plate lost its bolt group"))?;
    let mut inputs = group
        .spec
        .stored_inputs(group.parts.clone(), &decoded.definitions)?;
    let [l1u, l1v, l1w] = placement_to_local(&authored.placement, group.spec.point1_mm);
    let [l2u, l2v, l2w] = placement_to_local(&authored.placement, group.spec.point2_mm);
    if (l2u - l1u).abs() > FIT_MM || (l2w - l1w).abs() > FIT_MM || l2v <= l1v {
        return Err(unsupported("a bolt row that runs up the plate's long axis"));
    }
    let pitch = group.spec.spacings_mm.first().copied();
    if group
        .spec
        .spacings_mm
        .iter()
        .any(|interval| pitch.is_none_or(|pitch| (interval - pitch).abs() > FIT_MM))
    {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "the stored station intervals are not equal",
        ));
    }
    let first_station = l1v + group.spec.offset_start_mm;
    let last_station = first_station + group.spec.spacings_mm.iter().sum::<f64>();
    let below = first_station - v0;
    let above = v1 - last_station;
    if below < -FIT_MM || above < -FIT_MM {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "a stored station lies outside the plate",
        ));
    }
    // The new length must take a whole number of the stored intervals between the same end
    // offsets; otherwise a row would be invented, and nothing is written.
    let span = (new_v1 - new_v0) - below - above;
    let stations = stations(span, pitch)?;
    // Each end of the row travels with the edge its stations keep their offset from.
    inputs.point1_mm = placement_to_world(
        &authored.placement,
        [l1u, l1v + ((new_v0 + below) - first_station), l1w],
    );
    inputs.point2_mm = placement_to_world(
        &authored.placement,
        [l2u, l2v + ((new_v1 - above) - last_station), l2w],
    );
    inputs.spacing =
        BoltSpacing::Spacings(pitch.map_or_else(Vec::new, |pitch| vec![pitch; stations - 1]));

    let mut reshaped = authored.clone();
    reshaped.contour_points_mm = contour.clone();
    reshaped
        .hole_records
        .retain(|record| record.owner != Some(end_plate.group));
    let drilled = redrill_reshaped(
        base_request,
        control,
        op_id,
        end_plate.group,
        inputs,
        &reshaped,
    )?;
    // The contact weld follows the plate as it is now, holes included.
    let edited: Vec<&PartRecord> = drilled.parts.iter().collect();
    let grooved = crate::weld::follow_edited_parts(
        base_request,
        control,
        &edited,
        end_plate.plate,
        [&authored.placement; 2],
        false,
        op_id,
    )?;
    let mut changes = vec![steel_layer::contour(
        definition.to_string(),
        contour.clone(),
    )];
    changes.extend(drilled.changes);
    // The grooves are cut last, so a part they changed has its final body there.
    changes.retain(|change| {
        !matches!(change, Change::Mesh(mesh) if grooved.parts.iter().any(|part| part.id().to_string() == mesh.id))
    });
    changes.extend(grooved.changes);
    let footprint = Footprint::for_update(end_plate.plate, false, false, true, false, None)?
        .union(drilled.footprint)?
        .union(grooved.footprint)?
        .union(dependencies)?;
    let holes_of = |owned: ElementId| {
        let of_group = |owner: Option<ElementId>| owner == Some(end_plate.group);
        drilled
            .parts
            .iter()
            .find(|part| part.id() == owned)
            .map_or(0, |part| match part {
                PartRecord::Plate(plate) => plate
                    .authored
                    .hole_records
                    .iter()
                    .filter(|record| of_group(record.owner))
                    .count(),
                PartRecord::Member(member) => member
                    .authored
                    .hole_records
                    .iter()
                    .filter(|record| of_group(record.owner))
                    .count(),
            })
    };
    let solved = EndPlateExtensionsSolved {
        contour_points_mm: contour,
        length_mm: new_v1 - new_v0,
        stations,
        pitch_mm: pitch,
        end_offsets_mm: [below, above],
        plate_holes: holes_of(end_plate.plate),
        member_holes: holes_of(end_plate.column),
    };
    Ok((solved, changes, footprint))
}

/// Decides one end plate extension edit against the verified head without writing anything:
/// the contour, the station pattern and the holes the commit would write. The commit decides
/// again on its own base, so a solve is a preview, never a promise.
pub fn solve_end_plate_extensions(
    store: &RevisionStore,
    context: &CommandContext,
    request: &EndPlateExtensions,
) -> Result<EndPlateExtensionsSolved, Refusal> {
    request.validate_arguments()?;
    let control = control();
    let (_, base) = load_base(store, &context.project, &context.workspace)?;
    let base_request = open_base(&base)?;
    let (end_plate, prims) = bound(&base_request, &control, request.owner)?;
    let dependencies = crate::record::end_plate_reads(&prims, end_plate, request.owner)?;
    Ok(plan(
        &base_request,
        &control,
        context.op_id,
        request,
        end_plate,
        &prims,
        dependencies,
    )?
    .0)
}

/// Changes the extensions of an `end_plate_v1` plate through its owner and publishes the next
/// revision as one undo unit, or replays the operation.
///
/// Steps, each failing closed: admit the request; open and verify the head; resolve the owner
/// on the pinned base; decide the replay from the recorded request, before the role state, so an
/// accepted operation stays idempotent; decide the edit; author exactly its changes through the
/// owner; check the layer engine's write set against the declared footprint; commit through
/// U06/U07 with the strict verifier.
pub fn update_end_plate_extensions(
    store: &RevisionStore,
    context: &CommandContext,
    request: &EndPlateExtensions,
    hook: &mut dyn CommitHook,
) -> Result<EndPlateExtensionsChange, Refusal> {
    request.validate_arguments()?;
    let fingerprint = request.content_fingerprint()?;
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    let before: BTreeMap<String, ContentDigest> = base
        .assets
        .iter()
        .map(|asset| (asset.name.clone(), asset.digest))
        .collect();
    let base_request = open_base(&base)?;
    let op_host = host_uuid(&context.op_id.to_string())?;
    let (end_plate, prims) = bound(&base_request, &control, request.owner)?;
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        digest_of(b"the accepted request is decided from the operation's revision")
    })?;
    let recorded_request = match &prior {
        PriorOp::Accepted { .. } => crate::command_evidence::accepted(store, &op_host)?
            .map(|(evidence, _)| evidence.fingerprint),
        PriorOp::Unseen => None,
    };
    if recorded_request.is_some_and(|recorded| recorded == fingerprint) {
        return Ok(EndPlateExtensionsChange {
            replayed: true,
            revision: replay_summary(&head, recorded)?,
            footprint: None,
            changed_layers: Vec::new(),
            solved: None,
        });
    }
    if let PriorOp::Accepted { .. } = prior {
        return Err(CommandError::new(
            ErrorCode::OpIdReuse,
            "op_id",
            "operation id was accepted with different content",
        )
        .into());
    }
    let dependencies = crate::record::end_plate_reads(&prims, end_plate, request.owner)?;
    let (solved, changes, footprint) = plan(
        &base_request,
        &control,
        context.op_id,
        request,
        end_plate,
        &prims,
        dependencies,
    )?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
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
        Some(request.owner),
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
            project: &project,
            workspace: &workspace,
            revision_id: &context.revision_id,
            op: op_host,
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(EndPlateExtensionsChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        solved: Some(solved),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing, clippy::unwrap_used)]

    use super::{rectangle, stations};
    use beamcraft_model::error::ErrorCode;
    use beamcraft_model::limits::MAX_BOLT_GROUP_SIZE;

    #[test]
    fn a_row_keeps_its_pitch_and_refuses_every_other_span() {
        // Four and six intervals of 70, and the single station of a spanless row.
        assert_eq!(stations(280., Some(70.)).unwrap(), 5);
        assert_eq!(stations(420., Some(70.)).unwrap(), 7);
        assert_eq!(stations(0., Some(70.)).unwrap(), 1);
        for span in [290., -1., 35., 140.01, f64::NAN] {
            assert_eq!(
                stations(span, Some(70.)).unwrap_err().code,
                ErrorCode::InvalidArgument,
                "{span}"
            );
        }
        // A row of one station stays one station on any span but a negative one.
        assert_eq!(stations(140., None).unwrap(), 1);
        assert_eq!(
            stations(-1., None).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        // A pitch that divides nothing and a count past what a group may hold are refused,
        // never allocated.
        for pitch in [0., -70., f64::NAN] {
            assert_eq!(
                stations(70., Some(pitch)).unwrap_err().code,
                ErrorCode::InvalidArgument,
                "{pitch}"
            );
        }
        let last = (MAX_BOLT_GROUP_SIZE - 1) as f64 * 70.;
        let past = MAX_BOLT_GROUP_SIZE as f64 * 70.;
        assert_eq!(stations(last, Some(70.)).unwrap(), MAX_BOLT_GROUP_SIZE);
        assert_eq!(
            stations(past, Some(70.)).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn a_rectangle_is_told_from_any_other_four_point_contour() {
        let square = [
            [0., 0., 0.],
            [175., 0., 0.],
            [175., 540., 0.],
            [0., 540., 0.],
        ];
        assert_eq!(rectangle(&square), Some([[0., 0.], [175., 540.]]));
        // The same rectangle, started at another corner and the other way round.
        assert_eq!(
            rectangle(&[square[2], square[3], square[0], square[1]]),
            Some([[0., 0.], [175., 540.]])
        );
        // A point off the axes, a point off the plane and a missing corner are not a rectangle.
        let skewed = [
            [0., 0., 0.],
            [175., 10., 0.],
            [175., 540., 0.],
            [0., 540., 0.],
        ];
        let tilted = [
            [0., 0., 1.],
            [175., 0., 0.],
            [175., 540., 0.],
            [0., 540., 0.],
        ];
        assert_eq!(rectangle(&skewed), None);
        assert_eq!(rectangle(&tilted), None);
        assert_eq!(rectangle(&square[..3]), None);
    }
}
