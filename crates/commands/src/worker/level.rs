// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, unknown_outcome};
use crate::level::{create_levels, level_series, update_level};
use crate::project::creation::fresh_id;
use beamcraft_engine::limits::MAX_ELEMENTS;
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::{command::UpdateLevel, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

/// Creates or edits project levels in the model worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditLevel {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Requested change.
    pub edit: LevelEdit,
}

/// One level revision requested from the model worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LevelEdit {
    /// Creates multiple levels from a spacing expression.
    Create {
        /// The first elevation and subsequent spacings in millimetres.
        elevations: String,
        /// Optional explicit names separated by commas.
        names: String,
    },
    /// Updates the selected level.
    Update {
        /// Level identity.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
        /// New name when it changes.
        name: Option<String>,
        /// New elevation in millimetres when it changes.
        elevation_mm: Option<f64>,
        /// Whether assigned beams and columns follow an elevation change.
        move_elements: bool,
    },
    /// Removes an unused level.
    Delete {
        /// Level identity.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
    },
}

/// Applies a level change and reports how many members moved with it.
pub fn edit_level_at(
    worker: &Path,
    request: EditLevel,
    control: &Control,
) -> Result<usize, Failure> {
    match exchange(worker, Request::EditLevel(request), Some(control))? {
        (Reply::LevelEdited { moved }, bundle) if moved <= MAX_ELEMENTS && bundle.is_empty() => {
            Ok(moved)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit(request: EditLevel) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let actor = request.actor.as_deref();
    let moved = match request.edit {
        LevelEdit::Create { elevations, names } => {
            let context = super::element::mutation_context(actor)?;
            let batch = level_series(&elevations, &names, || {
                Ok(ElementId::from_uuid(fresh_id()?))
            })?;
            create_levels(&store, &context, &batch, &mut NoFault)?
                .moved
                .len()
        }
        LevelEdit::Update {
            id,
            name,
            elevation_mm,
            move_elements,
        } => {
            let context = super::element::mutation_context(actor)?;
            let update = UpdateLevel {
                target_id: id,
                name,
                elevation_mm,
                move_elements,
            };
            update_level(&store, &context, &update, &mut NoFault)?
                .moved
                .len()
        }
        LevelEdit::Delete { id } => {
            super::element::commit_delete(&store, id, actor)?;
            0
        }
    };
    Ok((Reply::LevelEdited { moved }, Vec::new()))
}
