// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! T03 adapter: `ArrayElements` for one part or a linear selection, committed as one revision.
//!
//! Every copy is an independent duplicate (a P05 copy rule: fresh identity, freshly minted
//! operation records, the source's level), and the whole array is authored in one batch, so one
//! undo step takes every copy back. The source prims are never written; the declared footprint
//! is the union of the per-copy copy footprints and is checked against the layer engine's own
//! write set. Honesty limits: the copies join no assembly and take no connections (DV-REL-011),
//! as a single copy; a shared-definition source duplicates independently, it does not instance.

use crate::CommandContext;
use crate::copy::{PartRecord, creation_changes, not_found};
use crate::definition::material_lookup;
use crate::plate::{decode, evaluate_decoded, prior_op_with, replay_summary};
use crate::publication::{PublicationTail, prepare_and_publish};
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, RevisionStore, Uuid7};
use beamcraft_layer_engine::Reader;
use beamcraft_layer_engine::authored::{Change, schema_identity};
use beamcraft_layer_engine::index::{ElementId as LayerElementId, LinkTarget};
use beamcraft_model::command::CommandError;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, base_of, control, digest_of, has_head, host_uuid, integrity, load_base,
    open_base, summarize,
};
use std::collections::BTreeSet;
use steel::engine::transaction::PriorOp;
use steel::model::command::{ArrayElements, ArrayStep};

/// Reserves identities for an admitted number of copies.
pub fn array_ids(
    count: usize,
    fresh: impl FnMut(usize) -> Result<ElementId, Refusal>,
) -> Result<Vec<ElementId>, Refusal> {
    ArrayElements::validate_count(count)?;
    (0..count).map(fresh).collect()
}

/// Inputs of one `array-linear` or `array-polar` call beyond the command itself.
#[derive(Debug, Clone)]
pub struct ArrayRequest {
    /// The logical operation.
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The acting user (trusted context).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet; an array in such a store is `NOT_FOUND`.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet.
    pub workspace: WorkspaceId,
    /// The command.
    pub command: ArrayElements,
}

/// Result of `array_elements`.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrayed {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The copies, in array order.
    pub elements: Vec<PartRecord>,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
}

/// Arrays every copy of one source part and publishes the next revision, or replays the
/// operation.
///
/// Steps, each failing closed: admit the request; open and verify the head; find the source;
/// build every copy's authored state at its stepped placement (the bodies are the source's);
/// decide replay from the host ledger; refuse a copy identity that is already in use; author
/// all copies with U02 in one batch; check the layer engine's writes against the declared
/// footprint; commit through U06/U07 with the strict verifier.
pub fn array_elements(
    store: &RevisionStore,
    request: &ArrayRequest,
    hook: &mut dyn CommitHook,
) -> Result<Arrayed, Refusal> {
    let context = CommandContext {
        op_id: request.op_id,
        revision_id: request.revision_id,
        actor: request.actor.clone(),
        project: request.project,
        workspace: request.workspace,
    };
    array_commands(
        store,
        &context,
        std::slice::from_ref(&request.command),
        hook,
    )
}

/// Arrays a set of independent sources at the same linear step in one logical operation.
/// Copies are returned in source order, then step order. The existing per-array copy cap
/// bounds the entire selection, and a refusal of any source leaves the store unchanged.
pub fn array_selection(
    store: &RevisionStore,
    context: &CommandContext,
    commands: &[ArrayElements],
    hook: &mut dyn CommitHook,
) -> Result<Arrayed, Refusal> {
    let first = commands
        .first()
        .ok_or_else(|| Refusal::invalid("an array needs a source"))?;
    if !matches!(first.step, ArrayStep::Linear { .. }) {
        return Err(Refusal::invalid("a group supports only a linear array"));
    }
    let count = commands
        .len()
        .checked_mul(first.new_ids.len())
        .unwrap_or(usize::MAX);
    ArrayElements::validate_count(count)?;
    let mut identities = BTreeSet::new();
    for command in commands {
        command.validate_arguments()?;
        if command.step != first.step
            || command.new_ids.len() != first.new_ids.len()
            || command.name != first.name
        {
            return Err(Refusal::invalid(
                "a group array must share its step, name and copy count",
            ));
        }
        if !identities.insert(command.source_id) {
            return Err(Refusal::new(
                ErrorCode::DuplicateId,
                "an array source repeats",
            ));
        }
    }
    for id in commands.iter().flat_map(|command| &command.new_ids) {
        if !identities.insert(*id) {
            return Err(Refusal::new(
                ErrorCode::DuplicateId,
                "an array copy identity repeats or equals a source",
            ));
        }
    }
    array_commands(store, context, commands, hook)
}

fn reuse() -> Refusal {
    CommandError::new(
        ErrorCode::OpIdReuse,
        "op_id",
        "operation id was accepted with different content",
    )
    .into()
}

fn array_commands(
    store: &RevisionStore,
    context: &CommandContext,
    commands: &[ArrayElements],
    hook: &mut dyn CommitHook,
) -> Result<Arrayed, Refusal> {
    let first = commands
        .first()
        .ok_or_else(|| integrity("the array has no source"))?;
    let grouped = commands.len() > 1;
    // Keep the original single-source fingerprint unchanged; the group fingerprint binds
    // the entire ordered selection, including its generated identities and step parameters.
    let fingerprint = if grouped {
        let mut bytes = b"BeamCraft/T03/ArraySelection/v1\0".to_vec();
        bytes.extend_from_slice(&(commands.len() as u64).to_le_bytes());
        for command in commands {
            bytes.extend_from_slice(command.content_fingerprint()?.as_bytes());
        }
        digest_of(&bytes)?
    } else {
        first.content_fingerprint()?
    };
    let control = control();
    let op_host = host_uuid(&context.op_id.to_string())?;
    let ids = || commands.iter().flat_map(|command| &command.new_ids);
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    if !has_head(&head) {
        return Err(not_found());
    }
    // A group is one actual publication, or one command carried by an outer batch. Read
    // the immutable accepted request and revision rather than guessing from part of the head.
    if grouped
        && let Some((accepted, revision)) = crate::command_evidence::accepted(store, &op_host)?
    {
        if accepted.fingerprint != fingerprint {
            return Err(reuse());
        }
        let mut reader = Reader::default();
        let opened = reader.open(open_base(&base_of(&revision)?)?, &control)?;
        let decoded = decode(&reader, &opened, &control)?;
        let (plates, members) = evaluate_decoded(&decoded)?;
        let elements = ids()
            .map(|&id| {
                PartRecord::find(&plates, &members, id).ok_or_else(|| {
                    integrity("replayed array copy is absent from the accepted revision")
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(Arrayed {
            replayed: true,
            elements,
            revision: summarize(revision.info()),
            footprint: None,
            changed_layers: Vec::new(),
        });
    }
    let before: std::collections::BTreeMap<String, _> = base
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
    let (plates, members, definitions, levels, instances) = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        let decoded = decode(&reader, &opened, &control)?;
        let (plates, members) = evaluate_decoded(&decoded)?;
        for command in commands {
            if decoded
                .plates
                .iter()
                .any(|(p, _)| p.id == command.source_id)
                && !plates.iter().any(|p| p.authored.id == command.source_id)
            {
                return Err(CommandError::new(
                    ErrorCode::DependencyUnavailable,
                    "source_id",
                    "arraying an unsupported plate is not implemented",
                )
                .into());
            }
        }
        (
            plates,
            members,
            decoded.definitions,
            decoded.levels,
            decoded.instances,
        )
    };
    let materials = material_lookup(&definitions);
    // Resolve every source on the same verified base and build all independent copies
    // before authoring any layer; no source is changed by a preceding source in the group.
    let mut copies = Vec::new();
    for command in commands {
        let source_copies =
            if let Some(source) = PartRecord::find(&plates, &members, command.source_id) {
                source.arrayed(command, &materials)?
            } else if crate::weld::is_weld(&base_request, &command.source_id, &control)? {
                return Err(CommandError::new(
                    ErrorCode::DependencyConflict,
                    "source_id",
                    "a weld has element links that an array does not carry over",
                )
                .with_rule("DV-REL-011")
                .into());
            } else if crate::bolt::is_bolt(&base_request, &command.source_id, &control)? {
                return Err(CommandError::new(
                    ErrorCode::DependencyConflict,
                    "source_id",
                    "a bolt group has element links that an array does not carry over",
                )
                .with_rule("DV-REL-011")
                .into());
            } else if crate::level::is_level(&base_request, &command.source_id, &control)? {
                return Err(CommandError::new(
                    ErrorCode::UnsupportedProperty,
                    "source_id",
                    "a level is not arrayed",
                )
                .into());
            } else {
                return Err(not_found());
            };
        copies.extend(source_copies);
    }
    for copy in &copies {
        if let Some(digest) = copy.material() {
            materials(&digest)?;
        }
    }
    // The array is a replay when the head holds every copy of the source's current state and
    // none of them is itself an instance.
    let held: Vec<Option<PartRecord>> = ids()
        .map(|id| PartRecord::find(&plates, &members, *id))
        .collect();
    let any_held = held.iter().any(Option::is_some);
    // Preserve the single-source legacy replay behavior. If a durable fingerprint exists,
    // also check it: the caller may not replay a subset of a group under the same op_id.
    if !grouped {
        let complete = held.iter().zip(&copies).all(|(head_copy, copy)| {
            head_copy
                .as_ref()
                .is_some_and(|h| h.same_state(copy) && !instances.is_instance(h.id()))
        });
        let (prior, recorded) = prior_op_with(store, &op_host, || {
            if complete {
                Ok(fingerprint)
            } else {
                digest_of(b"no accepted request matches the head state")
            }
        })?;
        match prior {
            PriorOp::Accepted { fingerprint: seen } if seen == fingerprint => {
                match crate::command_evidence::accepted(store, &op_host) {
                    Ok(Some((accepted, _))) if accepted.fingerprint != fingerprint => {
                        return Err(reuse());
                    }
                    // Legacy standalone arrays can have no request evidence; their original
                    // head-state check above remains the fallback in that case.
                    Err(e) if e.code != ErrorCode::DependencyUnavailable => return Err(e),
                    _ => {}
                }
                let elements = held
                    .iter()
                    .map(|h| {
                        h.clone()
                            .ok_or_else(|| integrity("replayed element is absent from the head"))
                    })
                    .collect::<Result<Vec<_>, Refusal>>()?;
                return Ok(Arrayed {
                    replayed: true,
                    elements,
                    revision: replay_summary(&head, recorded)?,
                    footprint: None,
                    changed_layers: Vec::new(),
                });
            }
            PriorOp::Accepted { .. } => return Err(reuse()),
            PriorOp::Unseen => {}
        }
    }
    if any_held {
        return Err(CommandError::new(
            ErrorCode::DuplicateId,
            "new_ids",
            "a copy identity is already in use",
        )
        .into());
    }

    // The copies stay on each source's level (D2), as a single copy does. Union the
    // actual per-copy footprints through the same bounded footprint implementation.
    let pairs = || {
        commands.iter().flat_map(|command| {
            command
                .new_ids
                .iter()
                .map(move |id| (command.source_id, *id))
        })
    };
    let mut footprint: Option<Footprint> = None;
    for ((source_id, id), copy) in pairs().zip(&copies) {
        let canonical = match instances.definition(source_id) {
            Ok(id) => id,
            Err(e) if e.code == ErrorCode::NotFound => source_id,
            Err(e) => return Err(e.into()),
        };
        let mut one = Footprint::for_copy(source_id, id, copy.profile(), copy.material())?;
        if canonical != source_id {
            one = one.union(Footprint::for_copy(canonical, id, copy.profile(), copy.material())?)?;
        }
        if let Some(level) = levels.level_of(&source_id) {
            one = one.union(Footprint::for_level(id, Some(level))?)?;
        }
        footprint = Some(match footprint {
            Some(all) => all.union(one)?,
            None => one,
        });
    }
    let footprint = footprint.ok_or_else(|| integrity("the array produced no copies"))?;
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    // The links the adapter does not carry over must not be dropped silently: the layer engine
    // plans every copy, dropping assembly membership and connections (DV-REL-011) and keeping
    // the definition and level links.
    let index = author.element_index(&opened.context, &control)?;
    let is_level_link = |l: &beamcraft_layer_engine::index::PlannedLink| {
        l.name == "bim:level" && matches!(l.target, LinkTarget::Element(_))
    };
    for (source_id, id) in pairs() {
        let plan = index.copy_plan(
            &LayerElementId::parse(&source_id.to_string())?,
            &LayerElementId::parse(&id.to_string())?,
        )?;
        if plan
            .links
            .iter()
            .any(|l| !matches!(l.target, LinkTarget::Definition(_)) && !is_level_link(l))
        {
            return Err(CommandError::new(
                ErrorCode::DependencyConflict,
                "source_id",
                "the source has element links that an array does not carry over yet",
            )
            .with_rule("DV-REL-011")
            .into());
        }
    }
    let mut changes = Vec::new();
    for copy in &copies {
        changes.extend(creation_changes(copy)?);
    }
    for (source_id, id) in pairs() {
        if let Some(level) = levels.level_of(&source_id) {
            changes.push(Change::Level {
                id: id.to_string(),
                level: Some(level.to_string()),
            });
        }
    }
    let (committed, changed_layers) = prepare_and_publish(
        &mut author,
        &opened,
        changes,
        &footprint,
        &before,
        PublicationTail {
            store,
            control: &control,
            schema,
            fingerprint,
            project: &project,
            workspace: &workspace,
            revision_id: &context.revision_id,
            op: op_host,
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    Ok(Arrayed {
        replayed: false,
        elements: copies,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
    })
}
