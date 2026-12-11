// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, unknown_outcome};
use crate::definition::{DefineRequest, ProfileGeometry, define};
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::digest::ContentDigest;
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::model::definition::SectionProperties;

/// Creates an immutable profile definition in a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewProfile {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Section geometry.
    pub geometry: ProfileGeometry,
    /// Optional catalogue designation.
    pub designation: Option<String>,
}

/// Publishes a profile using the same verified definition operation as the CLI.
pub fn define_profile_at(
    worker: &Path,
    request: NewProfile,
    control: &Control,
) -> Result<ContentDigest, Failure> {
    match exchange(worker, Request::DefineProfile(request), Some(control))? {
        (Reply::DefinedProfile(digest), bundle) if bundle.is_empty() => Ok(digest),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit(request: NewProfile) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let definition = request
        .geometry
        .record(SectionProperties {
            designation: request.designation,
            ..SectionProperties::default()
        })?
        .named(None);
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let defined = define(
        &store,
        &DefineRequest::new(context, definition),
        &mut NoFault,
    )?;
    Ok((Reply::DefinedProfile(defined.digest), Vec::new()))
}
