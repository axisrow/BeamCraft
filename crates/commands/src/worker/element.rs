// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, request_limit, unknown_outcome};
use crate::assembly::{Edit, Removal, assemblies, plan_removal};
use crate::project::creation::fresh_id;
use crate::transform::{SelectionTransform, TransformSelection, transform_selection};
use beamcraft_engine::limits::MAX_ELEMENTS;
use beamcraft_host::{
    control::{Cancellation, Control},
    revision::{NoFault, RevisionStore},
};
use beamcraft_model::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use beamcraft_model::limits::MAX_FOOTPRINT_ENTRIES;
use serde::{Deserialize, Serialize};
use session::{Refusal, pipeline::host_uuid};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use steel::model::command::CopyElement;

pub(super) fn mutation_context(actor: Option<&str>) -> Result<crate::CommandContext, Refusal> {
    let actor = match actor {
        Some(actor) => host_uuid(actor)?,
        None => host_uuid(&fresh_id()?.to_string())?,
    };
    Ok(crate::CommandContext {
        op_id: OpId::from_uuid(fresh_id()?),
        revision_id: RevisionId::from_uuid(fresh_id()?),
        actor,
        project: ProjectId::from_uuid(fresh_id()?),
        workspace: WorkspaceId::from_uuid(fresh_id()?),
    })
}

/// Deletes one element from its current model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteElement {
    /// Model store.
    pub store: PathBuf,
    /// Element to remove.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Acting identity when supplied by the client.
    pub actor: Option<String>,
}

/// Copies a part, either independently or as an instance of its shared definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CopyPart {
    /// Model store.
    pub store: PathBuf,
    /// Part to copy.
    #[serde(with = "crate::view::identity")]
    pub source: ElementId,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Model-space displacement in millimetres.
    pub offset_mm: [f64; 3],
    /// Whether the copy shares its canonical definition with the source.
    pub instance: bool,
}

/// Copies one or more selected elements at a shared offset as one revision, carrying along every
/// bolt or hole group whose connected parts are all included in the selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CopySelection {
    /// Model store.
    pub store: PathBuf,
    /// Selected element identities in selection order.
    #[serde(with = "crate::view::identity::list")]
    pub sources: Vec<ElementId>,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Where the copies stand relative to the sources.
    pub transform: SelectionTransform,
}

/// Moves, turns or mirrors selected parts as one revision, with the bolt and hole groups whose
/// connected parts are all included.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransformParts {
    /// Model store.
    pub store: PathBuf,
    /// Selected element identities in selection order.
    #[serde(with = "crate::view::identity::list")]
    pub ids: Vec<ElementId>,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// The transform every part takes.
    pub transform: SelectionTransform,
}

/// The committed result of copying a selection.
#[derive(Debug, Serialize, Deserialize)]
pub struct SelectionCopied {
    /// Copied part identities in source order.
    #[serde(with = "crate::view::identity::list")]
    pub parts: Vec<ElementId>,
    /// Dependent bolt or hole group identities created with the copied parts.
    #[serde(with = "crate::view::identity::list")]
    pub bolt_groups: Vec<ElementId>,
    /// Revision holding the change.
    pub revision: crate::catalog::Revision,
    /// Whether an existing operation was replayed.
    pub replayed: bool,
}

/// Removes selected elements with the welds and bolt groups that join them, adjusting affected
/// assembly memberships first.
#[derive(Debug, Serialize, Deserialize)]
pub struct DeleteSelection {
    /// Model store.
    pub store: PathBuf,
    /// Target identities in selection order.
    #[serde(with = "crate::view::identity::list")]
    pub ids: Vec<ElementId>,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
}

/// The result of a model write against a known element.
#[derive(Debug, Serialize, Deserialize)]
pub struct ChangedElement {
    /// Target identity.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Revision holding the change.
    pub revision: crate::catalog::Revision,
    /// Whether an existing operation was replayed.
    pub replayed: bool,
}

/// Deletes an element through the existing model admission and publication pipeline.
pub fn delete_element_at(
    executable: &Path,
    request: DeleteElement,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let id = request.id;
    match exchange(executable, Request::DeleteElement(request), Some(control))? {
        (Reply::DeletedElement(change), bundle) if change.id == id && bundle.is_empty() => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

/// Deletes a selection through the verified assembly and element operations as one revision.
/// A refused step leaves the model unchanged; a selection beyond the footprint bound of one
/// revision is published in several.
pub fn delete_selection_at(
    executable: &Path,
    request: DeleteSelection,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    if request.ids.len() > MAX_ELEMENTS {
        return Err(request_limit());
    }
    match exchange(executable, Request::DeleteSelection(request), Some(control))? {
        (Reply::SelectionDeleted(last), bundle) if bundle.is_empty() => Ok(last),
        _ => Err(unknown_outcome()),
    }
}

/// Copies one part through the same application operation used by the CLI.
pub fn copy_part_at(
    executable: &Path,
    request: CopyPart,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let source = request.source;
    match exchange(executable, Request::CopyPart(request), Some(control))? {
        (Reply::CopiedPart(change), bundle) if change.id != source && bundle.is_empty() => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

/// Copies a selection (and any bolt or hole groups whose connected parts are all included) as one
/// atomic revision.
pub fn copy_selection_at(
    executable: &Path,
    request: CopySelection,
    control: &Control,
) -> Result<SelectionCopied, Failure> {
    if request.sources.len() > MAX_ELEMENTS {
        return Err(request_limit());
    }
    match exchange(executable, Request::CopySelection(request), Some(control))? {
        (Reply::SelectionCopied(copied), bundle)
            if !copied.parts.is_empty() && bundle.is_empty() =>
        {
            Ok(copied)
        }
        _ => Err(unknown_outcome()),
    }
}

/// Moves, turns or mirrors selected parts as one revision; the reply names the first of them.
pub fn transform_parts_at(
    executable: &Path,
    request: TransformParts,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    if request.ids.len() > MAX_ELEMENTS {
        return Err(request_limit());
    }
    match exchange(executable, Request::TransformParts(request), Some(control))? {
        (Reply::PartsTransformed(change), bundle) if bundle.is_empty() => Ok(change),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn transform_parts(input: TransformParts) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&input.store)?;
    let change = transform_selection(
        &store,
        &TransformSelection {
            context: mutation_context(input.actor.as_deref())?,
            ids: input.ids,
            transform: input.transform,
        },
        &mut NoFault,
    )?;
    Ok((
        Reply::PartsTransformed(ChangedElement {
            id: change
                .parts
                .first()
                .copied()
                .ok_or_else(|| Refusal::invalid("no part was transformed"))?,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}

pub(super) fn copy_part(input: &CopyPart) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&input.store)?;
    let context = mutation_context(input.actor.as_deref())?;
    let id = ElementId::from_uuid(fresh_id()?);
    if !input.instance {
        let change = crate::copy::copy_selection(
            &store,
            &crate::copy::CopySelectionRequest {
                op_id: context.op_id,
                revision_id: context.revision_id,
                actor: context.actor,
                project: context.project,
                workspace: context.workspace,
                source_ids: vec![input.source],
                new_ids: Some(vec![id]),
                name: None,
                transform: SelectionTransform::Move(input.offset_mm),
            },
            &mut NoFault,
        )?;
        let copied_id = change
            .elements
            .first()
            .map(|e| e.id())
            .ok_or_else(|| Refusal::invalid("no part was copied"))?;
        return Ok((
            Reply::CopiedPart(ChangedElement {
                id: copied_id,
                revision: (&change.revision).into(),
                replayed: change.replayed,
            }),
            Vec::new(),
        ));
    }
    let request = crate::copy::CopyRequest {
        op_id: context.op_id,
        revision_id: context.revision_id,
        actor: context.actor,
        project: context.project,
        workspace: context.workspace,
        command: CopyElement {
            source_id: input.source,
            new_id: id,
            name: None,
            offset_mm: input.offset_mm,
        },
    };
    let change = crate::copy::copy_instance(&store, &request, &mut NoFault)?;
    Ok((
        Reply::CopiedPart(ChangedElement {
            id: change.element.id(),
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}

pub(super) fn copy_selection(input: &CopySelection) -> Result<(Reply, Vec<u8>), Refusal> {
    if input.sources.len() > MAX_ELEMENTS {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "the selection exceeds the model element limit",
        ));
    }
    steel::layer::install();
    let store = crate::view::open_store(&input.store)?;
    let context = mutation_context(input.actor.as_deref())?;
    let change = crate::copy::copy_selection(
        &store,
        &crate::copy::CopySelectionRequest {
            op_id: context.op_id,
            revision_id: context.revision_id,
            actor: context.actor,
            project: context.project,
            workspace: context.workspace,
            source_ids: input.sources.clone(),
            new_ids: None,
            name: None,
            transform: input.transform,
        },
        &mut NoFault,
    )?;
    Ok((
        Reply::SelectionCopied(SelectionCopied {
            parts: change.elements.iter().map(|e| e.id()).collect(),
            bolt_groups: change.bolt_groups,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}

pub(super) fn delete(input: &DeleteElement) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&input.store)?;
    let change = commit_delete(&store, input.id, input.actor.as_deref())?;
    Ok((Reply::DeletedElement(change), Vec::new()))
}

pub(super) fn commit_delete(
    store: &RevisionStore,
    id: ElementId,
    actor: Option<&str>,
) -> Result<ChangedElement, Refusal> {
    let context = mutation_context(actor)?;
    let request = crate::delete::DeleteRequest {
        op_id: context.op_id,
        revision_id: context.revision_id,
        actor: context.actor,
        project: context.project,
        workspace: context.workspace,
        command: beamcraft_model::command::DeleteElement { target_id: id },
    };
    let change = crate::delete::delete_element(store, &request, &mut NoFault)?;
    Ok(ChangedElement {
        id,
        revision: (&change.revision).into(),
        replayed: change.replayed,
    })
}

pub(super) fn delete_selection(input: &DeleteSelection) -> Result<(Reply, Vec<u8>), Refusal> {
    if input.ids.len() > MAX_ELEMENTS {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "the selection exceeds the model element limit",
        ));
    }
    steel::layer::install();
    let store = crate::view::open_store(&input.store)?;
    let (bolts, groups) = crate::bolt::bolt_listing(&store)?;
    let selected: BTreeSet<_> = input.ids.iter().copied().collect();
    let welds = crate::weld::welds(&store)?;
    let was_weld: BTreeSet<_> = welds.iter().map(|weld| weld.id).collect();
    // A weld or bolt group goes with any part it joins: it cannot outlive one.
    let connections: BTreeSet<_> = welds
        .into_iter()
        .map(|weld| (weld.id, vec![weld.main, weld.secondary]))
        .chain(
            bolts
                .into_iter()
                .map(|bolt| (bolt.id, vec![bolt.main, bolt.secondary])),
        )
        .chain(groups.into_iter().map(|group| (group.id, group.parts)))
        .filter(|(id, parts)| {
            selected.contains(id) || parts.iter().any(|part| selected.contains(part))
        })
        .map(|(id, _)| id)
        .collect();
    let dissolved: BTreeSet<_> = assemblies(&store)?
        .into_iter()
        .map(|assembly| assembly.id)
        .filter(|id| selected.contains(id))
        .collect();
    let actor = input.actor.as_deref();
    let mut last = None;
    // Every step is drafted and published once: a refused step leaves the model as it was, and
    // one undo brings the whole selection back. Only a selection too large for the footprint of
    // one revision takes several.
    let mut batch = crate::batch::BatchSession::new(&store);
    batch.open()?;
    let mut run = |step: Removal| -> Result<(), Refusal> {
        let drafted = session::draft::with(|draft| draft.union.entry_count()).unwrap_or(0);
        if drafted > MAX_FOOTPRINT_ENTRIES / 2 {
            publish_batch(&mut batch, actor)?;
            batch.open()?;
        }
        last = Some(match step {
            Removal::Assembly(edit) => super::assembly::commit(&store, &edit, actor)?.id,
            Removal::Element(id) => commit_delete(&store, id, actor)?.id,
        });
        Ok(())
    };
    for id in &dissolved {
        run(Removal::Assembly(Edit::Explode { id: *id }))?;
    }
    // A dissolved assembly took its workshop welds with it.
    let gone: BTreeSet<_> = if dissolved.is_empty() {
        BTreeSet::new()
    } else {
        let left: BTreeSet<_> = crate::weld::welds(&store)?.iter().map(|w| w.id).collect();
        was_weld.difference(&left).copied().collect()
    };
    for id in connections.difference(&gone) {
        run(Removal::Element(*id))?;
    }
    // A deleted weld takes parts out of their assembly, so the rest is planned from what is left.
    let rest: Vec<_> = input
        .ids
        .iter()
        .filter(|id| !dissolved.contains(*id) && !connections.contains(*id))
        .copied()
        .collect();
    for step in plan_removal(&assemblies(&store)?, &rest) {
        run(step)?;
    }
    let published = match last {
        Some(_) => Some(publish_batch(&mut batch, actor)?),
        None => None,
    };
    let (Some(id), Some(revision)) = (last, published) else {
        return Err(Refusal::invalid("nothing is selected"));
    };
    Ok((
        Reply::SelectionDeleted(ChangedElement {
            id,
            revision,
            replayed: false,
        }),
        Vec::new(),
    ))
}

pub(super) fn publish_batch(
    batch: &mut crate::batch::BatchSession<'_>,
    actor: Option<&str>,
) -> Result<crate::catalog::Revision, Refusal> {
    let context = mutation_context(actor)?;
    let control = Control::new(Some(120_000), Cancellation::default())
        .map_err(|error| Refusal::new(error.code, error.message()))?;
    let done = batch.commit(context.op_id, &context.revision_id, &control, &mut NoFault)?;
    Ok((&session::pipeline::summarize(&done.committed.info)).into())
}
