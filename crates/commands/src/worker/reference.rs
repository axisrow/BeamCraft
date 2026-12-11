// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, malformed, unknown_outcome};
use crate::project::creation::fresh_id;
use crate::reference::{
    AttachRequest, Ids, Summary, attach_reference, correct_wrapper_units, inspect_references,
    move_wrapper, plan_placement,
};
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::id::ElementId;
use beamcraft_model::reference::{
    CorrectReferenceUnits, MoveReference, UnitsInterpretation, UpAxis, check_source_path,
};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

/// Absolute placement of a reference wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReferencePosition {
    /// Translation in model millimetres.
    pub translation_mm: [f64; 3],
    /// Rotation about Z in degrees.
    pub rotation_deg: f64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "UpAxis")]
enum Axis {
    Y,
    Z,
}

/// Explicit interpretation of a reference's source length and up direction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReferenceUnits {
    /// Metres per native source unit.
    pub meters_per_unit: f64,
    /// Source's up axis.
    #[serde(with = "Axis")]
    pub up_axis: UpAxis,
}

/// A write to a reference wrapper in the current model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ReferenceEdit {
    /// Pins a local source file and adds its wrapper.
    Attach {
        /// Source path text, classified before reading.
        source: String,
        /// Model label, or the file's own name.
        name: Option<String>,
        /// Wrapper placement.
        position: ReferencePosition,
    },
    /// Replaces a wrapper's placement.
    Move {
        /// Wrapper identity.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
        /// Replacement placement.
        position: ReferencePosition,
    },
    /// Sets or clears a unit correction.
    Units {
        /// Wrapper identity.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
        /// Correction, or absence to clear it.
        units: Option<ReferenceUnits>,
    },
}

/// One reference edit in the model worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditReference {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Requested change.
    pub edit: ReferenceEdit,
}

/// Lists the reference wrappers of the verified head.
pub fn references_at(
    worker: &Path,
    store: PathBuf,
    control: &Control,
) -> Result<Vec<Summary>, Failure> {
    match exchange(worker, Request::ListReferences { store }, Some(control))? {
        (Reply::References(rows), bundle) if bundle.is_empty() => Ok(rows),
        _ => Err(malformed()),
    }
}

/// Applies a bounded reference edit through the isolated worker.
pub fn edit_reference_at(
    worker: &Path,
    request: EditReference,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let target = match &request.edit {
        ReferenceEdit::Attach { .. } => None,
        ReferenceEdit::Move { id, .. } | ReferenceEdit::Units { id, .. } => Some(*id),
    };
    match exchange(worker, Request::EditReference(request), Some(control))? {
        (Reply::ReferenceEdited(change), bundle)
            if target.is_none_or(|id| id == change.id) && bundle.is_empty() =>
        {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn list(store: &Path) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    let rows = inspect_references(&store)?
        .references
        .iter()
        .map(Summary::from)
        .collect();
    Ok((Reply::References(rows), Vec::new()))
}

pub(super) fn commit(request: EditReference) -> Result<(Reply, Vec<u8>), Refusal> {
    if let ReferenceEdit::Attach { source, .. } = &request.edit {
        check_source_path(source)?;
    }
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let ids = Ids {
        op_id: context.op_id,
        revision_id: context.revision_id,
        actor: context.actor,
        project: context.project,
        workspace: context.workspace,
    };
    let (id, revision, replayed) = match request.edit {
        ReferenceEdit::Attach {
            source,
            name,
            position,
        } => {
            let id = ElementId::from_uuid(fresh_id()?);
            let change = attach_reference(
                &store,
                &AttachRequest {
                    ids,
                    new_id: id,
                    name,
                    source_path: source,
                    placement: plan_placement(position.translation_mm, position.rotation_deg)?,
                },
                &mut NoFault,
            )?;
            (id, change.revision, change.replayed)
        }
        ReferenceEdit::Move { id, position } => {
            let command = MoveReference {
                target_id: id,
                placement: plan_placement(position.translation_mm, position.rotation_deg)?,
            };
            let change = move_wrapper(&store, &ids, &command, &mut NoFault)?;
            (id, change.revision, change.replayed)
        }
        ReferenceEdit::Units { id, units } => {
            let command = CorrectReferenceUnits {
                target_id: id,
                interpretation: units.map(|input| UnitsInterpretation {
                    meters_per_unit: input.meters_per_unit,
                    up_axis: input.up_axis,
                }),
            };
            let change = correct_wrapper_units(&store, &ids, &command, &mut NoFault)?;
            (id, change.revision, change.replayed)
        }
    };
    Ok((
        Reply::ReferenceEdited(ChangedElement {
            id,
            revision: (&revision).into(),
            replayed,
        }),
        Vec::new(),
    ))
}
