// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, unknown_outcome};
use crate::history::{Direction, Step, project_step, step};
use crate::project::creation::fresh_id;
use beamcraft_host::{control::Control, revision::NoFault};
use serde::{Deserialize, Serialize};
use session::{Refusal, pipeline::host_uuid};
use std::path::{Path, PathBuf};

/// The store whose undo and redo history is being navigated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryScope {
    /// A directly opened project store.
    Project(PathBuf),
    /// A personal workspace's draft store.
    Workspace(PathBuf),
}

/// Moves the selected model's history by one undo unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryStep {
    /// Directory and kind of history.
    pub scope: HistoryScope,
    /// Direction of the step.
    pub direction: Direction,
}

/// The new revision created by a history step.
#[derive(Debug, Serialize, Deserialize)]
pub struct HistoryChange {
    /// The revision whose bytes represent the restored state.
    pub revision: crate::catalog::Revision,
    /// Whether the same operation was already accepted.
    pub replayed: bool,
}

/// Undoes or redoes a project or draft revision through the isolated worker.
pub fn step_history_at(
    worker: &Path,
    request: HistoryStep,
    control: &Control,
) -> Result<HistoryChange, Failure> {
    match exchange(worker, Request::StepHistory(request), Some(control))? {
        (Reply::HistoryStepped(change), bundle) if bundle.is_empty() => Ok(change),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn run(request: &HistoryStep) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let (root, project) = match &request.scope {
        HistoryScope::Project(root) => (root, true),
        HistoryScope::Workspace(root) => (root, false),
    };
    let store = crate::view::open_store(root)?;
    let ids = Step {
        revision_id: host_uuid(&fresh_id()?.to_string())?,
        op_id: host_uuid(&fresh_id()?.to_string())?,
    };
    let change = if project {
        project_step(&store, root, request.direction, &ids, &mut NoFault)?
    } else {
        step(&store, root, request.direction, &ids, &mut NoFault)?
    };
    Ok((
        Reply::HistoryStepped(HistoryChange {
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}
