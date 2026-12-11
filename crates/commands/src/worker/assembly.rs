// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, malformed, unknown_outcome};
use crate::assembly::{AssemblyContext, AssemblyView, Edit};
use beamcraft_host::{
    control::Control,
    revision::{NoFault, RevisionStore},
};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

/// A change to an assembly in a project's model store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditAssembly {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Requested change.
    pub edit: Edit,
}

/// Lists the assemblies of one verified model head.
pub fn assemblies_at(
    worker: &Path,
    store: PathBuf,
    control: &Control,
) -> Result<Vec<AssemblyView>, Failure> {
    match exchange(worker, Request::ListAssemblies { store }, Some(control))? {
        (Reply::Assemblies(rows), bundle) if bundle.is_empty() => Ok(rows),
        _ => Err(malformed()),
    }
}

/// Runs one assembly edit through the model worker.
pub fn edit_assembly_at(
    worker: &Path,
    request: EditAssembly,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let subject = request.edit.subject();
    match exchange(worker, Request::EditAssembly(request), Some(control))? {
        (Reply::AssemblyChanged(change), bundle) if change.id == subject && bundle.is_empty() => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn list(store: &Path) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    Ok((
        Reply::Assemblies(crate::assembly::assemblies(&store)?),
        Vec::new(),
    ))
}

pub(super) fn edit(request: &EditAssembly) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let change = commit(&store, &request.edit, request.actor.as_deref())?;
    Ok((Reply::AssemblyChanged(change), Vec::new()))
}

pub(super) fn commit(
    store: &RevisionStore,
    edit: &Edit,
    actor: Option<&str>,
) -> Result<ChangedElement, Refusal> {
    let context = super::element::mutation_context(actor)?;
    let context = AssemblyContext {
        op_id: context.op_id,
        revision_id: context.revision_id,
        actor: context.actor,
        project: context.project,
        workspace: context.workspace,
    };
    let change = edit.commit(store, &context, &mut NoFault)?;
    Ok(ChangedElement {
        id: edit.subject(),
        revision: (&change.revision).into(),
        replayed: change.replayed,
    })
}
