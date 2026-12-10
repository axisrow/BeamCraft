// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{
    BoltEdit, EditBoltGroup, EditContour, EditGrid, EditLevel, Failure, GridOperation, LevelEdit,
    Reply, Request, UpdatePart, exchange, request_limit, unknown_outcome,
};
use crate::batch::BatchSession;
use crate::catalog::Revision;
use crate::part_creation::digest_option;
use crate::project::creation::fresh_id;
use beamcraft_host::{
    control::{Cancellation, Control},
    lease::StoreLease,
    revision::NoFault,
};
use beamcraft_model::{
    ErrorCode,
    id::{OpId, RevisionId},
};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

const MAX_EDITS: usize = 100;

/// A property edit that can participate in a pinned draft.
#[derive(Debug, Serialize, Deserialize)]
pub enum PropertyChange {
    /// Part properties or placement.
    Part(Box<UpdatePart>),
    /// Corners of a plate.
    Contour(EditContour),
    /// A placed bolt group.
    Bolt(Box<EditBoltGroup>),
    /// An authored grid.
    Grid(EditGrid),
    /// An authored level.
    Level(EditLevel),
}

/// A set of edits reviewed against a single revision, published as one undo step.
#[derive(Debug, Serialize, Deserialize)]
pub struct PropertyBatch {
    /// Model receiving the batch.
    pub store: PathBuf,
    /// Manifest reviewed in the properties panel.
    pub expected_manifest: String,
    /// Edits in the order they will be applied.
    pub changes: Vec<PropertyChange>,
}

/// Runs a pinned property batch in the worker.
pub fn property_batch_at(
    worker: &Path,
    batch: PropertyBatch,
    control: &Control,
) -> Result<Revision, Failure> {
    if batch.changes.len() > MAX_EDITS {
        return Err(request_limit());
    }
    match exchange(worker, Request::PropertyBatch(batch), Some(control))? {
        (Reply::PropertyBatch(revision), bundle) if bundle.is_empty() => Ok(revision),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit(request: PropertyBatch) -> Result<(Reply, Vec<u8>), Refusal> {
    if request.changes.is_empty() || request.changes.len() > MAX_EDITS {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "a property batch needs between one and 100 edits",
        ));
    }
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let _lease = StoreLease::shared(store.blobs())
        .map_err(|error| Refusal::new(error.code(), "the store lease is unavailable"))?;
    let mut batch = BatchSession::new(&store);
    let expected = digest_option(&request.expected_manifest)?;
    batch.open_at(Some(expected))?;
    let control = Control::new(Some(120_000), Cancellation::default())
        .map_err(|error| Refusal::new(error.code, error.message()))?;
    for change in request.changes {
        match change {
            PropertyChange::Part(edit) if edit.store == request.store => {
                super::update::update(*edit)?
            }
            PropertyChange::Contour(edit) if edit.store == request.store => {
                super::contour::commit(&edit)?
            }
            PropertyChange::Bolt(edit)
                if edit.store == request.store && matches!(edit.edit, BoltEdit::Update { .. }) =>
            {
                super::bolt::commit(*edit)?
            }
            PropertyChange::Grid(edit)
                if edit.store == request.store
                    && matches!(edit.operation, GridOperation::Update(_)) =>
            {
                super::grid::commit(edit)?
            }
            PropertyChange::Level(edit)
                if edit.store == request.store && matches!(edit.edit, LevelEdit::Update { .. }) =>
            {
                super::level::commit(edit)?
            }
            _ => {
                return Err(Refusal::invalid(
                    "each property edit must update the specified model",
                ));
            }
        };
    }
    let result = batch.commit(
        OpId::from_uuid(fresh_id()?),
        &RevisionId::from_uuid(fresh_id()?),
        &control,
        &mut NoFault,
    )?;
    let revision = result.committed.info;
    Ok((
        Reply::PropertyBatch(Revision {
            id: revision.revision().to_string(),
            manifest: revision.manifest_digest().to_string(),
            sequence: revision.sequence(),
        }),
        Vec::new(),
    ))
}
