// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Q03 recorded-input creation, listing and delete routing, through the same atomic
//! revision pipeline as the annotation commands.
//!
//! A record is an authored element of kind `record` with no engineering body: a declared
//! joint intent, the gap requirement of one declared weld connection, the corner-cut
//! requirement of one rib corner, or a value derived by a pinned calculator rule (contract
//! section 15.5). Nothing in the check harness writes records; only this explicit command
//! creates them, and only `delete-element` removes them. The declared scope and connection ids
//! are stored verbatim and may point at elements that stop existing later — the check reports
//! such a record as `target_unresolved` (contract section 4.3), and nothing auto-retargets it.
//! A derived value is admitted by the calculator before it is stored: the product re-checks the
//! number the agent computed (issue 858).
use crate::assembly::read_prims;
use crate::plate::{check_footprint, prior_op_with, replay_summary};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::footprint::Footprint;
use beamcraft_engine::record::{Thread, body_pin, reviews};
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionError, RevisionStore};
use beamcraft_json::{Json, Limits};
use beamcraft_layer_engine::authored::{
    Change, Element, Prepare, Shape, schema_identity, validate_layers,
};
use beamcraft_layer_engine::{Control, OpenRequest, Prim, Reader};
use beamcraft_model::command::CommandError;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use beamcraft_model::record::review::Review;
use beamcraft_model::record::{CreateRecord, DerivedMeasure, Record, RecordPayload};
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, base_of, control, host_uuid, integrity, load_base, open_base, summarize,
};
use std::collections::{BTreeMap, BTreeSet};
use steel::engine::calc::Derived;
use steel::engine::transaction::PriorOp;

/// Trusted context for a record creation, using the same identities as level creation.
pub type RecordContext = crate::level::LevelContext;

/// The committed or replayed result of a record creation.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordChange {
    /// Whether the operation was already committed.
    pub replayed: bool,
    /// Revision holding the result.
    pub revision: RevisionSummary,
    /// Declared writes, absent on replay.
    pub footprint: Option<Footprint>,
    /// Layers whose bytes changed.
    pub changed_layers: Vec<String>,
    /// The records at the resulting head, in identity order.
    pub records: Vec<Record>,
}

fn snapshot(request: OpenRequest, c: &Control) -> Result<Vec<Prim>, Refusal> {
    validate_layers(request.clone(), schema_identity()?, c)?;
    let mut reader = Reader::default();
    let opened = reader.open(request, c)?;
    read_prims(&reader, &opened.context, c)
}

/// The records of the verified head, in identity order. Empty for a store with no revision.
pub fn records(store: &RevisionStore) -> Result<Vec<Record>, Refusal> {
    let revision = match store.open() {
        Ok(r) => r,
        Err(RevisionError::NoRevision) => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    records_revision(&revision)
}

/// Records on the same base that a modelling edit uses, including an accumulated batch.
/// Unlike `records`, this is an edit adapter lookup, not a committed-head listing.
pub fn records_for_edit(
    store: &RevisionStore,
    context: &RecordContext,
) -> Result<Vec<Record>, Refusal> {
    if !session::draft::is_open() {
        return records(store);
    }
    let (_, base) = load_base(store, &context.project, &context.workspace)?;
    let prims = snapshot(open_base(&base)?, &control())?;
    read_records(&prims)
}

/// The records of one already verified revision, without reopening the head.
pub fn records_revision(
    revision: &beamcraft_host::revision::Revision,
) -> Result<Vec<Record>, Refusal> {
    records_and_prims(revision).map(|(records, _)| records)
}

/// Keep role references and their authoritative properties on the same validated layer read.
pub(crate) fn records_and_prims(
    revision: &beamcraft_host::revision::Revision,
) -> Result<(Vec<Record>, Vec<Prim>), Refusal> {
    let prims = snapshot(open_base(&base_of(revision)?)?, &control())?;
    let records = beamcraft_layer_engine::authored::record::read_records(&prims)?;
    Ok((records, prims))
}

/// Verified records and their current review states, derived from one revision.
#[derive(Debug, Default)]
pub struct ReviewReport {
    /// All declarations and events.
    pub records: Vec<Record>,
    /// Current decisions by stable root id.
    pub threads: BTreeMap<ElementId, Thread>,
}

impl ReviewReport {
    /// Only missing inputs for this exact scope prevent proceeding.
    pub fn blocked(&self, scope: &str) -> bool {
        self.threads
            .values()
            .any(|t| t.blocked_scope.as_deref() == Some(scope))
    }
    /// Stage keys with an open missing input, each once, in order.
    pub fn blocked_scopes(&self) -> Vec<&str> {
        let mut scopes: Vec<&str> = self
            .threads
            .values()
            .filter_map(|t| t.blocked_scope.as_deref())
            .collect();
        scopes.sort_unstable();
        scopes.dedup();
        scopes
    }
    /// Elements with an open missing input, each once.
    pub fn blocked_elements(&self) -> BTreeSet<ElementId> {
        self.threads
            .values()
            .flat_map(|t| t.blocked_elements.iter().copied())
            .collect()
    }
    /// Only an open missing input that names this element prevents proceeding.
    pub fn blocks_element(&self, element: &ElementId) -> bool {
        self.threads
            .values()
            .any(|t| t.blocked_elements.contains(element))
    }
}

/// Read the same review query for native and command-line clients.
pub fn review_report(store: &RevisionStore) -> Result<ReviewReport, Refusal> {
    let revision = match store.open() {
        Ok(r) => r,
        Err(RevisionError::NoRevision) => return Ok(ReviewReport::default()),
        Err(e) => return Err(e.into()),
    };
    let records = records_revision(&revision)?;
    let mut snapshot = None;
    for r in &records {
        if let RecordPayload::Review(Review::Note { camera, .. }) = &r.payload {
            camera_json(camera)?;
            if snapshot.is_none() {
                snapshot = Some(crate::plate::inspect_revision(&revision)?.snapshot);
            }
        }
    }
    let threads = reviews(&records, snapshot.as_ref())?;
    Ok(ReviewReport { records, threads })
}

/// Decode and verify the W01 snapshot independently of the original views file.
pub fn camera_json(camera: &str) -> Result<Json, Refusal> {
    let json = beamcraft_json::decode(camera.as_bytes(), &Limits::DEFAULT)
        .map_err(|_| integrity("invalid review camera"))?;
    beamcraft_host::views::view_from_json(&json)?.validate()?;
    Ok(json)
}

/// Pin the selected camera, world point and body in the observed revision.
/// Publication rechecks this pin against the actual transaction base.
pub fn note(
    store: &RevisionStore,
    id: ElementId,
    target: ElementId,
    point: [f64; 3],
    view: &beamcraft_engine::views::ModelView,
) -> Result<Review, Refusal> {
    view.validate()?;
    let bytes = beamcraft_host::views::view_to_json(view)?
        .encode(&Limits::DEFAULT)
        .map_err(|_| integrity("cannot encode review camera"))?;
    let camera =
        String::from_utf8(bytes).map_err(|_| integrity("invalid review camera encoding"))?;
    // A retry under the original operation id must fingerprint the original
    // placement, even after the target moved. create_record still checks the
    // entire request and refuses a different operation reusing the same id.
    if let Some(Record {
        payload: RecordPayload::Review(Review::Note { revision, mesh, .. }),
        ..
    }) = records(store)?.into_iter().find(|r| r.id == id)
    {
        return Ok(Review::Note {
            target,
            revision,
            mesh,
            point,
            camera,
        });
    }
    let inspection = crate::plate::inspect(store)?;
    let revision = beamcraft_model::id::RevisionId::parse(&inspection.revision.revision_id)
        .map_err(|_| integrity("invalid review revision"))?;
    let mesh = body_pin(&inspection.snapshot, &target)
        .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "review target is missing"))?;
    let review = Review::Note {
        target,
        revision,
        mesh,
        point,
        camera,
    };
    review.validate()?;
    Ok(review)
}

/// Whether a verified snapshot has this owned record identity (for `delete-element`).
pub(crate) fn is_record(
    request: &OpenRequest,
    id: &ElementId,
    c: &Control,
) -> Result<bool, Refusal> {
    let records = read_records(&snapshot(request.clone(), c)?)?;
    let found = records.iter().find(|r| r.id == *id);
    if found.is_some_and(|r| matches!(r.payload, RecordPayload::Review(_))) {
        return Err(Refusal::new(
            ErrorCode::DependencyConflict,
            "review history is immutable",
        ));
    }
    Ok(found.is_some())
}

fn read_records(prims: &[Prim]) -> Result<Vec<Record>, Refusal> {
    beamcraft_layer_engine::authored::record::read_records(prims).map_err(Refusal::from)
}

fn replay(
    store: &RevisionStore,
    context: &RecordContext,
    fingerprint: ContentDigest,
) -> Result<Option<RecordChange>, Refusal> {
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    let op = host_uuid(&context.op_id.to_string())?;
    let (prior, recorded) = prior_op_with(store, &op, || Ok(fingerprint))?;
    if let PriorOp::Accepted { .. } = prior {
        let (evidence, _) = crate::command_evidence::accepted(store, &op)?
            .ok_or_else(|| integrity("record operation has no request evidence"))?;
        if evidence.fingerprint != fingerprint {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        let listed = read_records(&snapshot(open_base(&base)?, &control())?)?;
        return Ok(Some(RecordChange {
            replayed: true,
            revision: replay_summary(&head, recorded)?,
            footprint: None,
            changed_layers: Vec::new(),
            records: listed,
        }));
    }
    Ok(None)
}

/// The calculator's verdict on the derivation a derived requirement rests on (contract section
/// 15.5): the rule is pinned, the inputs are its own and complete, the result is one of its
/// lengths or points, the recorded value has that form, and it is the value the rule derives.
/// Nothing for any other kind of record. The command adapter reports the calculator's own words;
/// [`create_record`] refuses the same derivation with a fixed message, so the engine API keeps
/// the guarantee on its own.
pub fn derivation(record: &Record) -> Result<(), steel::engine::calc::Refused> {
    match &record.payload {
        RecordPayload::DerivedRequirement(derived) => steel::engine::calc::verified(
            &derived.rule,
            &derived.inputs,
            &derived.result,
            match derived.measure {
                DerivedMeasure::Extent { required_mm, .. } => Derived::Length(required_mm),
                DerivedMeasure::Point { required, .. } => Derived::Point(required),
            },
        ),
        _ => Ok(()),
    }
}

/// What the calculator's refusal of a recorded derivation is at this engine API, where a
/// refusal carries a fixed message. The command adapter gives the calculator's own words.
fn derivation_refused(refused: steel::engine::calc::Refused) -> Refusal {
    let message = match refused.code {
        ErrorCode::NotFound => {
            "no calculator rule is pinned under this id, and a derived value rests on a pinned rule"
        }
        ErrorCode::LimitExceeded => "a derived value takes at most 24 inputs",
        ErrorCode::InvalidArgument => {
            "the calculator refuses the recorded rule, inputs, result or value"
        }
        _ => "the pinned rule derives no value from the recorded inputs",
    };
    Refusal::new(refused.code, message)
}

/// Create a record atomically, or replay the exact prior creation under the same operation
/// id. The declared ids are stored verbatim; their existence is not required here and is
/// judged at check time. A derived value is re-derived by its recorded rule and inputs first.
pub fn create_record(
    store: &RevisionStore,
    context: &RecordContext,
    command: &CreateRecord,
    hook: &mut dyn CommitHook,
) -> Result<RecordChange, Refusal> {
    command.validate_arguments()?;
    if session::draft::is_open()
        && !matches!(
            command.record.payload,
            RecordPayload::EndPlate(_)
                | RecordPayload::Rib(_)
                | RecordPayload::Sides(_)
                | RecordPayload::BasePlate(_)
        )
    {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "only end plate, base plate, rib and sides bindings can be created in a draft",
        ));
    }
    derivation(&command.record).map_err(derivation_refused)?;
    let fingerprint = command.content_fingerprint()?;
    if let Some(replayed) = replay(store, context, fingerprint)? {
        return Ok(replayed);
    }
    let c = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    if let RecordPayload::Review(Review::Note {
        target,
        revision,
        mesh,
        camera,
        ..
    }) = &command.record.payload
    {
        camera_json(camera)?;
        let current = head
            .as_ref()
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "review requires a committed head"))?;
        if summarize(current.info()).revision_id != revision.to_string()
            || body_pin(&crate::plate::inspect_revision(current)?.snapshot, target) != Some(*mesh)
        {
            return Err(Refusal::new(
                ErrorCode::DependencyConflict,
                "review target or revision changed",
            ));
        }
    }
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let request = open_base(&base)?;
    let prims = snapshot(request.clone(), &c)?;
    let listed = read_records(&prims)?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let op_host = host_uuid(&context.op_id.to_string())?;
    let elements = prims
        .iter()
        .filter_map(|p| p.element_id.as_deref())
        .map(ElementId::parse)
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|_| integrity("invalid element identity"))?;
    let footprint = beamcraft_engine::record::create(command, &listed, &elements)?;
    let footprint = match command.record.payload {
        RecordPayload::EndPlate(ep) => {
            // A column hosts the drilling of its two faces: a second end plate is the side
            // opposite the first, or it is refused (issue 947.4). A binding that repeats the
            // outputs of an owner is left to the ownership rules below.
            let hosted = listed.iter().find_map(|record| match record.payload {
                RecordPayload::EndPlate(other)
                    if other.column == ep.column && other.plate != ep.plate =>
                {
                    Some(other)
                }
                _ => None,
            });
            if let Some(other) = hosted
                && !crate::rib::opposite_faces(&request, other, ep)?
            {
                return Err(Refusal::new(
                    ErrorCode::InvalidArgument,
                    "a second end plate of a column sits on the face opposite the first",
                ));
            }
            footprint.union(end_plate_reads(&prims, ep, command.record.id)?)?
        }
        RecordPayload::Rib(rib) => footprint.union(crate::rib::rib_reads(
            &request,
            &prims,
            rib,
            command.record.id,
        )?)?,
        RecordPayload::Sides(sides) => footprint.union(crate::rib::sides_reads(
            &request,
            &prims,
            &listed,
            sides,
            command.record.id,
        )?)?,
        RecordPayload::BasePlate(bp) => {
            footprint.union(base_plate_reads(&prims, bp, command.record.id)?)?
        }
        _ => footprint,
    };
    let schema = schema_identity()?;
    let (mut author, opened) = crate::scope::open_author(store, request, false, schema, &c)?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes: vec![Change::Create(Element {
                id: command.record.id.to_string(),
                name: command.record.name.clone(),
                shape: Shape::Record(command.record.clone()),
                placement: beamcraft_layer_engine::authored::Placement {
                    translation_mm: [0.0; 3],
                    orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                material: None,
            })],
        },
        &c,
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
        return Err(integrity("unseen record creation reported as replayed"));
    }
    Ok(RecordChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        records: if session::draft::is_open() {
            let mut result = listed;
            result.push(command.record.clone());
            result.sort_by_key(|record| record.id);
            result
        } else {
            records(store)?
        },
    })
}

/// Validate the fixed end plate against the same pinned snapshot that will be
/// edited, including the workshop assembly and approval state.
pub(crate) fn end_plate_reads(
    prims: &[Prim],
    ep: beamcraft_model::record::EndPlate,
    owner: ElementId,
) -> Result<Footprint, Refusal> {
    use crate::plate::{property, text};
    use beamcraft_engine::footprint::{Entry, Group, Target};
    let conflict = || {
        Refusal::new(
            ErrorCode::DependencyConflict,
            "end plate requires an unapproved workshop joint and two-column drilling on the specified hosts",
        )
    };
    let find = |id: ElementId| {
        let id = id.to_string();
        prims
            .iter()
            .find(|p| p.element_id.as_deref() == Some(&id))
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "end plate role does not exist"))
    };
    let column = find(ep.column)?;
    let beam = find(ep.beam)?;
    let plate = find(ep.plate)?;
    let weld = find(ep.weld)?;
    let group = find(ep.group)?;
    fn link<'a>(p: &'a Prim, key: &str) -> &'a [String] {
        p.relationships
            .iter()
            .find(|r| r.name == key)
            .map_or(&[], |r| r.targets.as_slice())
    }
    let [parent] = link(beam, "bim:partOf") else {
        return Err(conflict());
    };
    let assembly = prims
        .iter()
        .find(|p| p.path == *parent)
        .ok_or_else(conflict)?;
    let assembly_id = ElementId::parse(assembly.element_id.as_deref().ok_or_else(conflict)?)
        .map_err(|_| conflict())?;
    if link(beam, "bim:partOf") != link(plate, "bim:partOf")
        || link(assembly, "bim:mainPart") != std::slice::from_ref(&beam.path)
        || property(weld, "steel:weld:location").and_then(text) != Some("workshop")
        || property(weld, "steel:weld:pathSource").and_then(text) != Some("contact")
        || property(group, "steel:bolt:holeMode").and_then(text) != Some("generate")
        || property(group, "steel:bolt:fastener").is_none()
        || !matches!(property(group,"steel:bolt:rowSpacingsMm"), Some(beamcraft_layer_engine::Value::Array(v)) if v.len()==1)
        || !matches!(link(weld,"bim:connects"),[a,b] if *a==beam.path && *b==plate.path)
        || !matches!(link(group,"bim:connects"),[a,b] if *a==column.path && *b==plate.path)
        || [column, beam, plate, assembly]
            .iter()
            .any(|p| property(p, beamcraft_layer_engine::authored::MARK_BASIS).is_some())
    {
        return Err(conflict());
    }
    let mut reads = Vec::new();
    for id in ep.roles().into_iter().chain([owner, assembly_id]) {
        for group in [
            Group::Lifecycle,
            Group::ShapeInputs,
            Group::Placement,
            Group::Relationship,
            Group::Mark,
        ] {
            reads.push(Entry {
                target: Target::Element(id),
                group,
            });
        }
    }
    Footprint::from_entries(&reads, &[]).map_err(Into::into)
}

/// Validate the fixed base plate against the same pinned snapshot that will be edited.
/// The role links and the anchor kind of the group are the layer's own check, on this
/// snapshot as on every reopen; here the pattern must drill and no role may be approved.
pub(crate) fn base_plate_reads(
    prims: &[Prim],
    bp: beamcraft_model::record::BasePlate,
    owner: ElementId,
) -> Result<Footprint, Refusal> {
    use crate::plate::{property, text};
    use beamcraft_engine::footprint::{Entry, Group, Target};
    let conflict = || {
        Refusal::new(
            ErrorCode::DependencyConflict,
            "base plate requires an unapproved plate and a drilling anchor pattern of one gauge",
        )
    };
    let find = |id: ElementId| {
        let id = id.to_string();
        prims
            .iter()
            .find(|p| p.element_id.as_deref() == Some(&id))
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "base plate role does not exist"))
    };
    let column = find(bp.column)?;
    let plate = find(bp.plate)?;
    let group = find(bp.anchors)?;
    if property(group, "steel:bolt:holeMode").and_then(text) != Some("generate")
        || property(group, "steel:bolt:fastener").is_none()
        || !matches!(property(group,"steel:bolt:rowSpacingsMm"), Some(beamcraft_layer_engine::Value::Array(v)) if v.len()==1)
        || [column, plate]
            .iter()
            .any(|p| property(p, beamcraft_layer_engine::authored::MARK_BASIS).is_some())
    {
        return Err(conflict());
    }
    let mut reads = Vec::new();
    for id in bp.roles().into_iter().chain([owner]) {
        for group in [
            Group::Lifecycle,
            Group::ShapeInputs,
            Group::Placement,
            Group::Relationship,
            Group::Mark,
        ] {
            reads.push(Entry {
                target: Target::Element(id),
                group,
            });
        }
    }
    Footprint::from_entries(&reads, &[]).map_err(Into::into)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_derivation_keeps_its_code_and_a_fixed_message() {
        for (code, message) in [
            (
                ErrorCode::NotFound,
                "no calculator rule is pinned under this id",
            ),
            (
                ErrorCode::LimitExceeded,
                "a derived value takes at most 24 inputs",
            ),
            (
                ErrorCode::InvalidArgument,
                "the calculator refuses the recorded rule, inputs",
            ),
            (
                ErrorCode::DependencyUnavailable,
                "the pinned rule derives no value from the recorded inputs",
            ),
        ] {
            let refusal = derivation_refused(steel::engine::calc::Refused {
                code,
                message: "the calculator's own words".to_owned(),
                missing_inputs: vec!["h".to_owned()],
            });
            assert_eq!(refusal.code, code);
            assert!(refusal.message.starts_with(message), "{}", refusal.message);
            assert!(refusal.rule_id.is_none());
        }
    }
}
