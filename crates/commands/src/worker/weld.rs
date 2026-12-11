// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, unknown_outcome};
use crate::project::creation::fresh_id;
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::id::ElementId;
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::model::command::{CreateWeld, WeldAssemble, WeldLocation, WeldSide, WeldSpec, WeldType};

#[derive(Serialize, Deserialize)]
#[serde(remote = "WeldLocation")]
enum Location {
    Workshop,
    Site,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "WeldSide")]
enum Side {
    Arrow,
    Other,
    Both,
}

/// Creates a fillet weld on two parts selected in the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewWeld {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Weld label.
    pub name: String,
    /// Main part identity.
    #[serde(with = "crate::view::identity")]
    pub main: ElementId,
    /// Secondary part identity.
    #[serde(with = "crate::view::identity")]
    pub secondary: ElementId,
    /// Fillet size in millimetres.
    pub size_mm: f64,
    /// Workshop or site.
    #[serde(with = "Location")]
    pub location: WeldLocation,
    /// The side of the joint relative to the main part.
    #[serde(with = "Side")]
    pub side: WeldSide,
}

/// Authors a weld through the same admission and publication as the CLI.
pub fn create_weld_at(
    worker: &Path,
    request: NewWeld,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    match exchange(worker, Request::CreateWeld(request), Some(control))? {
        (Reply::WeldCreated(change), bundle) if bundle.is_empty() => Ok(change),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit(request: NewWeld) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let id = ElementId::from_uuid(fresh_id()?);
    let command = CreateWeld {
        new_id: id,
        name: request.name,
        main_id: request.main,
        secondary_id: request.secondary,
        weld: WeldSpec {
            weld_type: WeldType::Fillet,
            size_mm: request.size_mm,
            location: request.location,
            side: request.side,
        },
        geometry: None,
        // The amendment default: a workshop weld joins its parts into one assembly.
        assemble: WeldAssemble::Auto,
    };
    let change = crate::weld::create_weld(&store, &context, &command, &mut NoFault)?;
    Ok((
        Reply::WeldCreated(ChangedElement {
            id,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}
