// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A store-bound draft batch shared by command clients.

use super::{BatchCommit, BatchCommitted, batchable_with_kind, commit_batch};
use crate::registry::Route;
use beamcraft_host::control::Control;
use beamcraft_host::ids::IdSource;
use beamcraft_host::revision::{CommitHook, RevisionStore, Uuid7};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{OpId, ProjectId, RevisionId, WorkspaceId};
use session::Refusal;
use session::draft::{self, BatchGuard};
use session::pipeline::load_base;
use std::collections::BTreeSet;

/// Verified base of the opened batch.
pub struct OpenedBatch {
    /// Manifest the batch is pinned to.
    pub manifest: ContentDigest,
    /// Sequence of that same revision.
    pub sequence: u64,
}

/// Holds one store and the batch guard bound to the current thread.
pub struct BatchSession<'a> {
    store: &'a RevisionStore,
    guard: Option<BatchGuard>,
    operations: BTreeSet<OpId>,
}

impl<'a> BatchSession<'a> {
    /// Binds the session to a store before opening a draft.
    pub fn new(store: &'a RevisionStore) -> Self {
        Self {
            store,
            guard: None,
            operations: BTreeSet::new(),
        }
    }

    /// Whether this session owns an open draft.
    pub fn is_open(&self) -> bool {
        self.guard.is_some() && draft::is_open()
    }

    /// Pins the verified store head as the base of a new draft.
    pub fn open(&mut self) -> Result<OpenedBatch, Refusal> {
        self.open_at(None)
    }

    /// Opens a draft, requiring the supplied revision when one is provided.
    pub fn open_at(&mut self, expected: Option<ContentDigest>) -> Result<OpenedBatch, Refusal> {
        if draft::is_open() {
            return Err(Refusal::invalid("a batch is already open"));
        }
        let mut ids = IdSource::system();
        let mut fresh = || {
            ids.next_id()
                .map_err(|_| Refusal::invalid("no identity could be generated"))
        };
        let project = ProjectId::from_uuid(fresh()?);
        let workspace = WorkspaceId::from_uuid(fresh()?);
        let (head, base) = load_base(self.store, &project, &workspace)?;
        let head = head.ok_or_else(|| {
            Refusal::new(
                ErrorCode::NotFound,
                "the store has no revision to batch on; create the first revision outside a batch",
            )
        })?;
        if expected.is_some_and(|digest| digest != base.digest) {
            return Err(Refusal::new(
                ErrorCode::BaseRevisionMismatch,
                "the model changed; reload the properties",
            ));
        }
        let opened = OpenedBatch {
            manifest: base.digest,
            sequence: head.info().sequence(),
        };
        drop(self.guard.take());
        self.operations.clear();
        self.guard = Some(draft::hold(base, opened.sequence)?);
        Ok(opened)
    }

    /// Checks whether a routed operation can execute in the current draft.
    pub fn admit(
        &mut self,
        route: Option<Route>,
        command: &str,
        operation: Option<OpId>,
    ) -> Result<(), Refusal> {
        self.admit_with_kind(route, command, operation, None)
    }

    /// Admit a command whose draft support depends on the requested record kind.
    pub fn admit_with_kind(
        &mut self,
        route: Option<Route>,
        command: &str,
        operation: Option<OpId>,
        kind: Option<&str>,
    ) -> Result<(), Refusal> {
        if !self.is_open() {
            return Ok(());
        }
        if !route.is_some_and(|route| batchable_with_kind(route, command, kind)) {
            return Err(Refusal::invalid(
                "only modelling commands may run inside a batch",
            ));
        }
        if let Some(op) = operation
            && !self.operations.insert(op)
        {
            return Err(Refusal::new(
                ErrorCode::OpIdReuse,
                "the operation id was already admitted into this batch",
            ));
        }
        Ok(())
    }

    /// Abandons the owned batch and returns the number of drafted operations, if any.
    pub fn abandon(&mut self) -> Option<usize> {
        if !self.is_open() {
            return None;
        }
        let commands = draft::take().map(|state| state.commands.len());
        self.operations.clear();
        self.guard = None;
        commands
    }

    /// Publishes the draft as one revision using its pinned base.
    pub fn commit(
        &mut self,
        op: OpId,
        revision: &RevisionId,
        control: &Control,
        hook: &mut dyn CommitHook,
    ) -> Result<BatchCommitted, Refusal> {
        let closed = || Refusal::invalid("no draft batch is open");
        if !self.is_open() {
            return Err(closed());
        }
        if control.remaining().is_err() {
            return Err(Refusal::new(
                ErrorCode::Cancelled,
                "the batch commit is cancelled",
            ));
        }
        let (project, workspace, base_generation) = draft::with(|state| {
            (
                state.base.project.clone(),
                state.base.workspace.clone(),
                state.base.generation,
            )
        })
        .ok_or_else(closed)?;
        let schema = beamcraft_layer_engine::authored::schema_identity()?;
        let op = Uuid7::parse(&op.to_string())
            .map_err(|_| Refusal::invalid("the operation identity is invalid"))?;
        let done = commit_batch(
            BatchCommit {
                store: self.store,
                op,
                revision_id: revision,
                schema,
                project: &project,
                workspace: &workspace,
                base_generation,
            },
            hook,
        );
        self.operations.clear();
        self.guard = None;
        done
    }
}
