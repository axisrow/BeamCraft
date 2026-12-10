// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, request_limit, unknown_outcome};
use crate::assembly::{Removal, assemblies, plan_removal};
use crate::project::creation::fresh_id;
use beamcraft_engine::limits::MAX_ELEMENTS;
use beamcraft_host::{
    control::Control,
    revision::{NoFault, RevisionStore},
};
use beamcraft_model::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use serde::{Deserialize, Serialize};
use session::{Refusal, pipeline::host_uuid};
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

/// Removes selected elements, adjusting affected assembly memberships first.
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

/// Deletes a selection through the verified assembly and element operations.
/// Each accepted step retains its own revision, including when a later step is refused.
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

pub(super) fn copy_part(input: &CopyPart) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&input.store)?;
    let context = mutation_context(input.actor.as_deref())?;
    let id = ElementId::from_uuid(fresh_id()?);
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
    let copy = if input.instance {
        crate::copy::copy_instance
    } else {
        crate::copy::copy_element
    };
    let change = copy(&store, &request, &mut NoFault)?;
    Ok((
        Reply::CopiedPart(ChangedElement {
            id: change.element.id(),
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
    let plan = plan_removal(&assemblies(&store)?, &input.ids);
    let actor = input.actor.as_deref();
    let mut last = None;
    for step in plan {
        last = Some(match step {
            Removal::Assembly(edit) => super::assembly::commit(&store, &edit, actor)?,
            Removal::Element(id) => commit_delete(&store, id, actor)?,
        });
    }
    let last = last.ok_or_else(|| Refusal::invalid("nothing is selected"))?;
    Ok((Reply::SelectionDeleted(last), Vec::new()))
}
