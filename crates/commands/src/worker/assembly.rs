// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{
    ChangedElement, Failure, Reply, Request, exchange, malformed, request_limit, unknown_outcome,
};
use crate::assembly::{AssemblyContext, AssemblyView, Edit};
use beamcraft_host::{
    control::Control,
    revision::{NoFault, RevisionStore},
};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::limits::MAX_FOOTPRINT_ENTRIES;
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

/// Most edits of one assembly gesture. At about a hundred bytes an edit, the request stays within
/// the worker's selection request budget.
pub const MAX_ASSEMBLY_EDITS: usize = 16_384;

/// One gesture on assemblies in a project's model store: its edits, applied in order as one
/// revision, the same as the CLI commands between `batch-open` and `batch-commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditAssembly {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Requested changes, in order. A refused one leaves the model as it was.
    pub edits: Vec<Edit>,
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

/// Runs one assembly gesture through the model worker. The reply names the subject of its last
/// edit. Only a gesture too large for the footprint of one revision is published in several.
pub fn edit_assembly_at(
    worker: &Path,
    request: EditAssembly,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    if request.edits.len() > MAX_ASSEMBLY_EDITS {
        return Err(request_limit());
    }
    let Some(subject) = request.edits.last().map(Edit::subject) else {
        return Err(Failure {
            code: ErrorCode::InvalidArgument,
            rule_id: None,
            message: "an assembly gesture needs at least one edit".into(),
        });
    };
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
    if request.edits.is_empty() || request.edits.len() > MAX_ASSEMBLY_EDITS {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "an assembly gesture needs between one and 16384 edits",
        ));
    }
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let actor = request.actor.as_deref();
    if let [edit] = request.edits.as_slice() {
        let change = commit(&store, edit, actor)?;
        return Ok((Reply::AssemblyChanged(change), Vec::new()));
    }
    // Every edit is drafted and the gesture published once: a refused edit leaves the model as it
    // was, and one undo takes the whole gesture back.
    let mut batch = crate::batch::BatchSession::new(&store);
    batch.open()?;
    let mut last = None;
    let mut edits = request.edits.iter().peekable();
    let mut published = None;
    while let Some(edit) = edits.next() {
        last = Some(commit(&store, edit, actor)?.id);
        let drafted = session::draft::with(|draft| draft.union.entry_count()).unwrap_or(0);
        if edits.peek().is_some() && drafted > MAX_FOOTPRINT_ENTRIES / 2 {
            super::element::publish_batch(&mut batch, actor)?;
            batch.open()?;
        }
        if edits.peek().is_none() {
            published = Some(super::element::publish_batch(&mut batch, actor)?);
        }
    }
    let (Some(id), Some(revision)) = (last, published) else {
        return Err(Refusal::invalid("the gesture has no edit"));
    };
    Ok((
        Reply::AssemblyChanged(ChangedElement {
            id,
            revision,
            replayed: false,
        }),
        Vec::new(),
    ))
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
