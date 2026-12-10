// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{
    Failure, MAX_REQUEST, Reply, Request, exchange, malformed, request_limit, unknown_outcome,
};
use crate::annotation::{CreatePlacement, View, create_annotation, placement, view};
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::id::ElementId;
use session::Refusal;
use std::path::Path;

/// Reads an annotation overlay from the accepted revision.
pub fn annotations_at(executable: &Path, store: &str, control: &Control) -> Result<View, Failure> {
    if store.len() > MAX_REQUEST {
        return Err(request_limit());
    }
    match exchange(
        executable,
        Request::ListAnnotations {
            store: store.to_owned(),
        },
        Some(control),
    )? {
        (Reply::Annotations(view), bundle) if bundle.is_empty() => Ok(view),
        _ => Err(malformed()),
    }
}

pub(super) fn read(store: &str) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    Ok((Reply::Annotations(view(&store)?), Vec::new()))
}

/// Creates one anchored annotation using the model worker.
pub fn create_annotation_at(
    executable: &Path,
    request: CreatePlacement,
    control: &Control,
) -> Result<(), Failure> {
    match exchange(
        executable,
        Request::CreateAnnotation(request),
        Some(control),
    )? {
        (Reply::CreatedAnnotation, bundle) if bundle.is_empty() => Ok(()),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn create(input: CreatePlacement) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&input.store)?;
    let context = super::element::mutation_context(None)?;
    let id = ElementId::from_uuid(crate::project::creation::fresh_id()?);
    let command = placement(id, input.name, input.placement.payload()?);
    create_annotation(&store, &context, &command, &mut NoFault)?;
    Ok((Reply::CreatedAnnotation, Vec::new()))
}
