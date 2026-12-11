// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use beamcraft_host::revision::Uuid7;
use beamcraft_model::id::{OpId, ProjectId, RevisionId, WorkspaceId};

/// Identities supplied with a model mutation.
#[derive(Debug, Clone)]
pub struct CommandContext {
    /// The logical operation.
    pub op_id: OpId,
    /// Identity of the revision this operation creates.
    pub revision_id: RevisionId,
    /// The acting user.
    pub actor: Uuid7,
    /// Project of a store that has no revision yet.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet.
    pub workspace: WorkspaceId,
}
