// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! T03 adapter: `ArrayElements` for a plate or a member, committed as one revision.
//!
//! Every copy is an independent duplicate (a P05 copy rule: fresh identity, freshly minted
//! operation records, the source's level), and the whole array is authored in one batch, so one
//! undo step takes every copy back. The source prims are never written; the declared footprint
//! is the union of the per-copy copy footprints and is checked against the layer engine's own
//! write set. Honesty limits: the copies join no assembly and take no connections (DV-REL-011),
//! as a single copy; a shared-definition source duplicates independently, it does not instance.
//! A group of sources (`array_selection`) is one array per source inside one batch, so the
//! whole group is one revision too.

use crate::copy::{PartRecord, creation_changes, derived_selection_uuid, not_found};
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
    Base, RevisionSummary, control, digest_of, has_head, host_uuid, integrity, load_base,
    open_base, summarize,
};
use steel::engine::transaction::PriorOp;
use steel::model::command::{ArrayElements, ArrayStep};

/// Reads the distances of a linear array as a grid's are written: spacings separated by spaces
/// or commas, `2*5000 3000` for two of 5000 mm and one of 3000 mm. Each one is a copy.
pub fn array_distances(text: &str) -> Result<Vec<f64>, CommandError> {
    use beamcraft_model::grid::{GridExpressionError, parse_grid_expression};
    // A grid family starts with the coordinate of its first line; here that is the source.
    let (_, positions) = parse_grid_expression(&format!("0 {text}")).map_err(|error| {
        let (code, message) = match error {
            GridExpressionError::Limit => (
                ErrorCode::LimitExceeded,
                "the distances are too many or too large",
            ),
            GridExpressionError::Spacing => (
                ErrorCode::InvalidArgument,
                "every distance is at least one millimetre",
            ),
            _ => (
                ErrorCode::InvalidArgument,
                "distances are a list like 2*5000 3000",
            ),
        };
        CommandError::new(code, "distances", message)
    })?;
    let distances: Vec<f64> = positions
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] => Some(b - a),
            _ => None,
        })
        .collect();
    ArrayElements::validate_count(distances.len())?;
    Ok(distances)
}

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

/// Result of `array_elements` and `array_selection`.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrayed {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The copies, in array order (of every source, in source order, for a group).
    pub elements: Vec<PartRecord>,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay and for a group, whose footprint is the
    /// batch commit's own.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay and for a group).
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
    let command = &request.command;
    command.validate_arguments()?;
    let control = control();
    let (head, base) = load_base(store, &request.project, &request.workspace)?;
    if !has_head(&head) {
        return Err(not_found());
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
        (
            plates,
            members,
            decoded.definitions,
            decoded.levels,
            decoded.instances,
        )
    };
    let materials = material_lookup(&definitions);
    let canonical = match instances.definition(command.source_id) {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::NotFound => command.source_id,
        Err(e) => return Err(e.into()),
    };
    // The engine builds every authored copy; the element-local bodies and quantities are the
    // source's, byte for byte, exactly as for one copy.
    let copies: Vec<PartRecord> =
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
    for copy in &copies {
        if let Some(digest) = copy.material() {
            materials(&digest)?;
        }
    }
    // The array is a replay when the head holds every copy of the source's current state and
    // none of them is itself an instance.
    let held: Vec<Option<PartRecord>> = command
        .new_ids
        .iter()
        .map(|id| PartRecord::find(&plates, &members, *id))
        .collect();
    let complete = held.iter().zip(&copies).all(|(head_copy, copy)| {
        head_copy
            .as_ref()
            .is_some_and(|h| h.same_state(copy) && !instances.is_instance(h.id()))
    });
    let any_held = held.iter().any(Option::is_some);

    let op_host = host_uuid(&request.op_id.to_string())?;
    let fingerprint = command.content_fingerprint()?;
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        if complete {
            Ok(fingerprint)
        } else {
            digest_of(b"no accepted request matches the head state")
        }
    })?;
    match prior {
        PriorOp::Accepted { fingerprint: seen } if seen == fingerprint => {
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
    if any_held {
        return Err(CommandError::new(
            ErrorCode::DuplicateId,
            "new_ids",
            "a copy identity is already in use",
        )
        .into());
    }

    // The copies stay on the source's level (D2), as a single copy does.
    let level = levels.level_of(&command.source_id);
    let mut footprint: Option<Footprint> = None;
    for (id, copy) in command.new_ids.iter().zip(&copies) {
        let mut one = Footprint::for_copy(command.source_id, *id, copy.profile(), copy.material())?;
        if canonical != command.source_id {
            one = one.union(Footprint::for_copy(
                canonical,
                *id,
                copy.profile(),
                copy.material(),
            )?)?;
        }
        if let Some(level) = level {
            one = one.union(Footprint::for_level(*id, Some(level))?)?;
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
    for id in &command.new_ids {
        let plan = index.copy_plan(
            &LayerElementId::parse(&command.source_id.to_string())?,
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
    if let Some(level) = level {
        for id in &command.new_ids {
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
            revision_id: &request.revision_id,
            op: op_host,
            op_id: request.op_id.to_string(),
            actor: request.actor.to_string(),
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

/// Inputs of one `array-linear` call over several source parts (#854): one array per source
/// at the shared step, published together as one revision.
#[derive(Debug, Clone)]
pub struct ArraySelectionRequest {
    /// The logical operation: the retry key of the whole group and the seed its per-source
    /// operations are derived from.
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The acting user (trusted context).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet; an array in such a store is `NOT_FOUND`.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet.
    pub workspace: WorkspaceId,
    /// The source parts, in the order the caller named them.
    pub source_ids: Vec<ElementId>,
    /// Identities of the copies of every source, in array order: one list per source.
    pub new_ids: Vec<Vec<ElementId>>,
    /// Label of every copy; the source label when `None`.
    pub name: Option<String>,
    /// The placement rule between neighbouring copies, the same for every source.
    pub step: ArrayStep,
}

/// Arrays every source of a group by the same step and publishes the whole group as one
/// revision, or replays the operation.
///
/// The pattern of `copy_selection`: one `array_elements` per source inside one batch — the
/// caller's open draft when there is one, else an owned batch committed here under the caller's
/// operation id — with the per-source operation and revision identities derived from that id,
/// so a retry rebuilds the same request. One source is the plain single array under the
/// caller's own operation id. A refusal of any source refuses the group: an owned batch is
/// abandoned whole and nothing partial is published.
pub fn array_selection(
    store: &RevisionStore,
    request: &ArraySelectionRequest,
    hook: &mut dyn CommitHook,
) -> Result<Arrayed, Refusal> {
    if request.source_ids.is_empty() {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "source_ids",
            "at least one source element is required",
        )
        .into());
    }
    if request.new_ids.len() != request.source_ids.len() {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "new_ids",
            "one list of copy identities per source is required",
        )
        .into());
    }
    let plan: Vec<(&ElementId, &[ElementId])> = request
        .source_ids
        .iter()
        .zip(request.new_ids.iter().map(Vec::as_slice))
        .collect();
    let array_of =
        |op_id: OpId, revision_id: RevisionId, source_id: ElementId, new_ids: &[ElementId]| {
            ArrayRequest {
                op_id,
                revision_id,
                actor: request.actor.clone(),
                project: request.project,
                workspace: request.workspace,
                command: ArrayElements {
                    source_id,
                    name: request.name.clone(),
                    new_ids: new_ids.to_vec(),
                    step: request.step.clone(),
                },
            }
        };
    if let [(source, new_ids)] = plan.as_slice() {
        return array_elements(
            store,
            &array_of(request.op_id, request.revision_id, **source, new_ids),
            hook,
        );
    }

    let mut owned_batch = if session::draft::is_open() {
        None
    } else {
        let mut session = crate::batch::BatchSession::new(store);
        session.open()?;
        Some(session)
    };

    let mut all_replayed = true;
    let mut elements = Vec::new();
    for (index, &(source, new_ids)) in plan.iter().enumerate() {
        let arrayed = array_elements(
            store,
            &array_of(
                OpId::from_uuid(derived_selection_uuid(request.op_id, b"array_op", index)?),
                RevisionId::from_uuid(derived_selection_uuid(request.op_id, b"array_rev", index)?),
                *source,
                new_ids,
            ),
            &mut beamcraft_host::revision::NoFault,
        )?;
        all_replayed &= arrayed.replayed;
        elements.extend(arrayed.elements);
    }

    let (replayed, revision) = if let Some(mut session) = owned_batch.take() {
        if all_replayed {
            session.abandon();
            let (current_head, _) = load_base(store, &request.project, &request.workspace)?;
            (
                true,
                summarize(
                    current_head
                        .as_ref()
                        .ok_or_else(|| integrity("a replayed group array has no head revision"))?
                        .info(),
                ),
            )
        } else {
            let batch_control = beamcraft_host::control::Control::new(
                Some(120_000),
                beamcraft_host::control::Cancellation::default(),
            )
            .map_err(|error| Refusal::new(error.code, error.message()))?;
            let committed =
                session.commit(request.op_id, &request.revision_id, &batch_control, hook)?;
            (
                matches!(
                    committed.committed.outcome,
                    beamcraft_host::revision::CommitOutcome::Replayed
                ),
                summarize(&committed.committed.info),
            )
        }
    } else {
        let (_, draft_base) = load_base(store, &request.project, &request.workspace)?;
        (
            all_replayed,
            RevisionSummary {
                revision_id: request.revision_id.to_string(),
                manifest_digest: draft_base.digest,
                sequence: 0,
                details: None,
            },
        )
    };

    Ok(Arrayed {
        replayed,
        elements,
        revision,
        footprint: None,
        changed_layers: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::array_distances;
    use beamcraft_model::error::ErrorCode;

    #[test]
    fn distances_are_written_as_on_a_grid() {
        assert_eq!(array_distances("2*5000").unwrap(), [5000.0, 5000.0]);
        assert_eq!(
            array_distances(" 2*5000, 3000.5 ").unwrap(),
            [5000.0, 5000.0, 3000.5]
        );
        for wrong in ["2*", "*5000", "2*-5000", "0*5000", "0", "abc", "2x5000"] {
            assert_eq!(
                array_distances(wrong).unwrap_err().code,
                ErrorCode::InvalidArgument,
                "{wrong}"
            );
        }
        for many in ["", "101*5000", "500*5000"] {
            assert_eq!(
                array_distances(many).unwrap_err().code,
                ErrorCode::LimitExceeded,
                "{many}"
            );
        }
    }
}
