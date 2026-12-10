// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, unknown_outcome};
use crate::edit::{ContourEdit, edit_contour};
use crate::part_creation::digest_option;
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::id::ElementId;
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

/// Edits one plate contour relative to the revision viewed by its caller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditContour {
    /// Model store.
    pub store: PathBuf,
    /// Plate being edited.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Acting profile, when supplied.
    pub actor: Option<String>,
    /// Digest of the revision on screen, when editing a displayed contour.
    pub expected_manifest: Option<String>,
    /// Authored change to one point, edge or corner.
    pub edit: ContourEdit,
}

/// Edits a verified contour and publishes one undoable revision through the model worker.
pub fn edit_contour_at(
    worker: &Path,
    request: EditContour,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let id = request.id;
    match exchange(worker, Request::EditContour(request), Some(control))? {
        (Reply::ContourChanged(change), bundle) if change.id == id && bundle.is_empty() => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit(request: &EditContour) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let expected = request
        .expected_manifest
        .as_deref()
        .map(digest_option)
        .transpose()?;
    let change = edit_contour(
        &store,
        &context,
        request.id,
        &request.edit,
        expected,
        &mut NoFault,
    )?;
    Ok((
        Reply::ContourChanged(ChangedElement {
            id: request.id,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}
