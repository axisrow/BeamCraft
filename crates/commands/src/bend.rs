// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A10 adapter: `BendPlate` for a plate, committed as the next revision.
//!
//! One owned bend operation record (fold or roll, F04 section 7 amendment A-2) is appended to
//! the target's authored state as seven parallel USD attributes, the bent body is re-evaluated
//! by the ordinary replay, and the mesh and quantity records are rewritten in the same
//! transaction, so the stored quantities are current again the moment the command is accepted.
//! One accepted command is one revision and therefore one undo unit (P07). Every instance of a
//! shared canonical plate takes the same records, as a cut does.
//!
//! Honesty limits: replay of an `op_id` is decided from the head model, as in `edit`. A bend
//! record is removed by undoing its command; there is no removal command in this slice.
//!
//! The directional pass (`CutByPass`, the maintainer's direction on upstream #769 item 6a)
//! rides the same transaction: the engine decides the flat portions the pass cuts and
//! authors one ordinary A04 hole record per portion on the developed blank; the adapter
//! writes the complete record set, re-evaluates the bent body and publishes one revision.
//! The record ids are checked across every record vocabulary and their retirement
//! histories, as in `hole`.

use crate::definition::material_lookup;
use crate::plate::{check_footprint, decode, evaluate_decoded, part_mesh_change};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionStore, Uuid7};
use beamcraft_layer_engine::Reader;
use beamcraft_layer_engine::authored::{Prepare, schema_identity};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{OpId, ProjectId, RevisionId, WorkspaceId};
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, control, has_head, host_uuid, integrity, load_base, open_base, summarize,
};
use std::collections::BTreeMap;
use steel::engine::bend::{PassHole, cut_by_pass};
use steel::engine::command::evaluate_plate;
use steel::engine::committed::PlateRecord;
use steel::layer as steel_layer;
use steel::model::command::{BendPlate, CutByPass};

fn not_found() -> Refusal {
    Refusal::from(beamcraft_model::command::CommandError::new(
        ErrorCode::NotFound,
        "target_id",
        "the element is not in the head revision",
    ))
}

fn reuse() -> Refusal {
    Refusal::from(beamcraft_model::command::CommandError::new(
        ErrorCode::OpIdReuse,
        "op_id",
        "operation id was accepted with different content",
    ))
}

/// Inputs of one `bend_plate` call beyond the command itself.
#[derive(Debug, Clone)]
pub struct BendRequest {
    /// The logical operation. A retry with the same id and identical content is a replay.
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The acting user (trusted context).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet; such a store is `NOT_FOUND`.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet.
    pub workspace: WorkspaceId,
    /// The command.
    pub command: BendPlate,
}

/// Result of one `bend_plate` command.
#[derive(Debug, Clone, PartialEq)]
pub struct BendApplied {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The target plate from the accepted revision, including on replay.
    pub plate: Box<PlateRecord>,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
}

/// Runs one `BendPlate` command and publishes the next revision, or replays the operation.
///
/// The plumbing follows `apply_cut`: open and verify the head, resolve the target, decide
/// replay from the accepted request evidence, apply through the engine admission, re-evaluate
/// the bent body, author the bend attributes and the rebuilt mesh (also on every instance that
/// shares the plate's definition) and commit as one transaction.
pub fn bend_plate_record(
    store: &RevisionStore,
    request: &BendRequest,
    hook: &mut dyn CommitHook,
) -> Result<BendApplied, Refusal> {
    let command = &request.command;
    command.validate_arguments()?;
    let fingerprint = command.content_fingerprint()?;
    // A replay must be recognizable before anything else is read.
    if let Some(replayed) = replay(store, request, fingerprint)? {
        return Ok(replayed);
    }
    let control = control();
    let (head, base) = load_base(store, &request.project, &request.workspace)?;
    if !has_head(&head) {
        return Err(not_found());
    }
    if let Some(replayed) = replay(store, request, fingerprint)? {
        return Ok(replayed);
    }
    let before: BTreeMap<String, ContentDigest> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let (plates, definitions, instances, groups) = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        // The bolt groups of this head from their records alone: the fold reads which parts a
        // group lists and its hole mode, and takes none of the world geometry of the bolt slice,
        // whose ceiling (a framed plate refuses a group) is not the fold's.
        let groups = crate::bolt::records_of(&crate::assembly::read_prims(
            &reader,
            &opened.context,
            &control,
        )?)?
        .2;
        let decoded = decode(&reader, &opened, &control)?;
        let (plates, _) = evaluate_decoded(&decoded)?;
        (plates, decoded.definitions, decoded.instances, groups)
    };
    let Some(record) = plates.iter().find(|r| r.authored.id == command.target_id) else {
        return Err(not_found());
    };
    // A group that generates holes does not serve a folded plate (A10), whether or not it owns
    // a record on it: a bolt group in `generate`, or a hole group in `only` whose holes are its
    // own. The plate folds once no such group lists it or an instance of its definition, which
    // the fold takes along. The engine refuses it while a group owns one of its records, with
    // the same rule.
    let bent_together = instances.group(command.target_id)?;
    if groups.iter().any(|group| {
        matches!(group.spec.hole_mode.as_str(), "generate" | "only")
            && group.parts.iter().any(|part| bent_together.contains(part))
    }) {
        return Err(beamcraft_model::command::CommandError::new(
            ErrorCode::DependencyConflict,
            "target_id",
            "a bolt group that generates holes lists the plate; set its hole mode to none, or \
             delete the group, before folding the plate",
        )
        .with_rule("DV-REL-009")
        .into());
    }
    // Every operation id of the project, from all record vocabularies and their retirement
    // histories: a retired identity is never reusable, as in `apply_cut`.
    let used: Vec<OpId> = plates
        .iter()
        .flat_map(|r| {
            r.authored
                .cuts
                .iter()
                .map(|c| c.operation_id)
                .chain(r.authored.hole_records.iter().map(|c| c.operation_id))
                .chain(r.authored.bends.iter().map(|c| c.operation_id))
        })
        .collect();
    let outcome =
        steel::engine::bend::bend_plate(command, Some(&record.authored), &|id| used.contains(id))?;
    let materials = material_lookup(&definitions);
    let material = outcome
        .authored
        .material
        .as_ref()
        .map(&materials)
        .transpose()?;
    let body = evaluate_plate(&outcome.authored)?;
    let quantities = body.quantities_for(material)?;
    let element = PlateRecord {
        authored: outcome.authored.clone(),
        body,
        quantities,
    };
    let mut footprint = outcome.footprint.clone();
    footprint = footprint.union(instances.dependencies(command.target_id)?)?;
    let mut changes = vec![
        steel_layer::bends(
            command.target_id.to_string(),
            element.authored.bends.clone(),
        ),
        part_mesh_change(&element)?,
    ];
    // Every instance of a shared definition takes the same records and the same body.
    let mut others: Vec<PlateRecord> = Vec::new();
    for id in instances.group(command.target_id)? {
        if id == command.target_id {
            continue;
        }
        footprint = footprint.union(Footprint::for_update(id, false, false, true, false, None)?)?;
        let mut authored = plates
            .iter()
            .find(|p| p.authored.id == id)
            .ok_or_else(|| integrity("shared bend plate is not evaluated"))?
            .authored
            .clone();
        authored.bends = element.authored.bends.clone();
        let body = evaluate_plate(&authored)?;
        let material = authored.material.as_ref().map(&materials).transpose()?;
        let quantities = body.quantities_for(material)?;
        let other = PlateRecord {
            authored,
            body,
            quantities,
        };
        changes.push(part_mesh_change(&other)?);
        others.push(other);
    }
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: request.op_id.to_string(),
            actor: request.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes,
        },
        &control,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint,
            prepared: &prepared,
            schema,
            project: &project,
            workspace: &workspace,
            revision_id: &request.revision_id,
            op: host_uuid(&request.op_id.to_string())?,
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(BendApplied {
        replayed: false,
        plate: Box::new(element),
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers: changed,
    })
}

/// The accepted command evidence of this `op_id`, when the operation was already committed.
fn replay(
    store: &RevisionStore,
    request: &BendRequest,
    fingerprint: ContentDigest,
) -> Result<Option<BendApplied>, Refusal> {
    let op = host_uuid(&request.op_id.to_string())?;
    let Some((evidence, revision)) = crate::command_evidence::accepted(store, &op)? else {
        return Ok(None);
    };
    if evidence.fingerprint != fingerprint {
        return Err(reuse());
    }
    let old = crate::plate::inspect_revision(&revision)?;
    let plate = old
        .plates
        .iter()
        .find(|p| p.authored.id == request.command.target_id)
        .ok_or_else(|| integrity("accepted bend target missing from its revision"))?
        .clone();
    if !plate
        .authored
        .bends
        .iter()
        .any(|r| r.operation_id == request.command.operation_id)
    {
        return Err(integrity("accepted bend record missing from its revision"));
    }
    Ok(Some(BendApplied {
        replayed: true,
        plate: Box::new(plate),
        revision: old.revision,
        footprint: None,
        changed_layers: Vec::new(),
    }))
}

/// Inputs of one `cut_by_pass` call beyond the command itself.
#[derive(Debug, Clone)]
pub struct CutByPassRequest {
    /// The logical operation. A retry with the same id and identical content is a replay.
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The acting user (trusted context).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet; such a store is `NOT_FOUND`.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet.
    pub workspace: WorkspaceId,
    /// The command.
    pub command: CutByPass,
}

/// Result of one `cut_by_pass` command.
#[derive(Debug, Clone, PartialEq)]
pub struct CutByPassApplied {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The target plate from the accepted revision, including on replay.
    pub plate: Box<PlateRecord>,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
    /// The portions the pass cut, in the order it met them; empty for a replay.
    pub holes: Vec<PassHole>,
}

/// Runs one `CutByPass` command and publishes the next revision, or replays the operation.
///
/// The plumbing follows `add_hole_command`: open and verify the head, resolve the target,
/// decide replay from the accepted request evidence, let the engine decide the portions and
/// author the hole records on the developed blank, re-evaluate the bent body, write the
/// record set and the rebuilt mesh (also on every instance that shares the plate's
/// definition) and commit as one transaction.
pub fn cut_by_pass_record(
    store: &RevisionStore,
    request: &CutByPassRequest,
    hook: &mut dyn CommitHook,
) -> Result<CutByPassApplied, Refusal> {
    let command = &request.command;
    command.validate_arguments()?;
    let fingerprint = command.content_fingerprint()?;
    // A replay must be recognizable before anything else is read.
    if let Some(replayed) = replay_pass(store, request, fingerprint)? {
        return Ok(replayed);
    }
    let control = control();
    let (head, base) = load_base(store, &request.project, &request.workspace)?;
    if !has_head(&head) {
        return Err(not_found());
    }
    if let Some(replayed) = replay_pass(store, request, fingerprint)? {
        return Ok(replayed);
    }
    let before: BTreeMap<String, ContentDigest> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let (plates, members, definitions, instances, history, hole_history, member_hole_history) = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        let decoded = decode(&reader, &opened, &control)?;
        let (plates, members) = evaluate_decoded(&decoded)?;
        if decoded
            .plates
            .iter()
            .any(|(p, _)| p.id == command.target_id)
            && !plates.iter().any(|p| p.authored.id == command.target_id)
            && members.iter().all(|m| m.authored.id != command.target_id)
        {
            return Err(beamcraft_model::command::CommandError::new(
                ErrorCode::DependencyUnavailable,
                "target_id",
                "the target plate has no evaluated geometry to drill",
            )
            .into());
        }
        (
            plates,
            members,
            decoded.definitions,
            decoded.instances,
            decoded.cut_history,
            decoded.hole_history,
            decoded.member_hole_history,
        )
    };
    let record = plates
        .iter()
        .find(|r| r.authored.id == command.target_id)
        .ok_or_else(not_found)?;
    // The record ids are unused in the project, not only on the target (F04 section 4): one
    // project-wide space, as in `add_hole_command`.
    let used = |id: &OpId| {
        let id = *id;
        hole_history.values().any(|h| h.retired.contains(&id))
            || member_hole_history
                .values()
                .any(|h| h.retired.contains(&id))
            || history.values().any(|h| h.retired.contains(&id))
            || plates.iter().any(|p| {
                p.authored.hole_records.iter().any(|r| r.operation_id == id)
                    || p.authored.cuts.iter().any(|c| c.operation_id == id)
                    || p.authored.bends.iter().any(|b| b.operation_id == id)
            })
            || members.iter().any(|m| {
                m.authored.hole_records.iter().any(|r| r.operation_id == id)
                    || m.authored.cuts.iter().any(|c| c.operation_id == id)
            })
    };
    let materials = material_lookup(&definitions);
    let canonical = instances.definition(command.target_id)?;
    let outcome = cut_by_pass(
        command,
        Some(&record.authored),
        &used,
        hole_history
            .get(&command.target_id)
            .map_or(0, |h| usize::from(h.next_ordinal)),
    )?;
    let material = outcome
        .authored
        .material
        .as_ref()
        .map(&materials)
        .transpose()?;
    let body = evaluate_plate(&outcome.authored)?;
    let quantities = body.quantities_for(material)?;
    let element = PlateRecord {
        authored: outcome.authored.clone(),
        body,
        quantities,
    };
    // Every instance of a shared definition takes the same records and the same body.
    let mut others: Vec<PlateRecord> = Vec::new();
    for id in instances.group(command.target_id)? {
        if id == command.target_id {
            continue;
        }
        let mut authored = plates
            .iter()
            .find(|p| p.authored.id == id)
            .ok_or_else(|| integrity("shared drilled plate is not evaluated"))?
            .authored
            .clone();
        authored.hole_records = element.authored.hole_records.clone();
        let body = evaluate_plate(&authored)?;
        let material = authored.material.as_ref().map(&materials).transpose()?;
        let quantities = body.quantities_for(material)?;
        others.push(PlateRecord {
            authored,
            body,
            quantities,
        });
    }
    let mut changes = vec![
        steel_layer::hole_records(canonical.to_string(), element.authored.hole_records.clone()),
        part_mesh_change(&element)?,
    ];
    for other in &others {
        changes.push(part_mesh_change(other)?);
    }
    let mut footprint = outcome
        .footprint
        .clone()
        .union(instances.dependencies(command.target_id)?)?;
    for id in instances.group(command.target_id)? {
        if id != command.target_id {
            footprint =
                footprint.union(Footprint::for_update(id, false, false, true, false, None)?)?;
        }
    }
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: request.op_id.to_string(),
            actor: request.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes,
        },
        &control,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint,
            prepared: &prepared,
            schema,
            project: &project,
            workspace: &workspace,
            revision_id: &request.revision_id,
            op: host_uuid(&request.op_id.to_string())?,
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(CutByPassApplied {
        replayed: false,
        plate: Box::new(element),
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers: changed,
        holes: outcome.holes,
    })
}

/// The accepted command evidence of this `op_id`, when the operation was already committed.
fn replay_pass(
    store: &RevisionStore,
    request: &CutByPassRequest,
    fingerprint: ContentDigest,
) -> Result<Option<CutByPassApplied>, Refusal> {
    let op = host_uuid(&request.op_id.to_string())?;
    let Some((evidence, revision)) = crate::command_evidence::accepted(store, &op)? else {
        return Ok(None);
    };
    if evidence.fingerprint != fingerprint {
        return Err(reuse());
    }
    let old = crate::plate::inspect_revision(&revision)?;
    let plate = old
        .plates
        .iter()
        .find(|p| p.authored.id == request.command.target_id)
        .ok_or_else(|| integrity("accepted pass target missing from its revision"))?
        .clone();
    // The record of the first portion keeps the operation id.
    if !plate
        .authored
        .hole_records
        .iter()
        .any(|r| r.operation_id == request.command.operation_id)
    {
        return Err(integrity("accepted pass record missing from its revision"));
    }
    Ok(Some(CutByPassApplied {
        replayed: true,
        plate: Box::new(plate),
        revision: old.revision,
        footprint: None,
        changed_layers: Vec::new(),
        holes: Vec::new(),
    }))
}
