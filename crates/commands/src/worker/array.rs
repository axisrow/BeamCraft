// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, unknown_outcome};
use crate::array::{ArrayRequest, array_elements, array_ids};
use crate::project::creation::fresh_id;
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::digest::Sha256;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, Uuid7};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::model::command::{ArrayElements, ArrayStep};

#[derive(Serialize, Deserialize)]
#[serde(remote = "ArrayStep")]
enum Step {
    Linear {
        direction: [f64; 3],
        distances_mm: Vec<f64>,
    },
    Polar {
        point_mm: [f64; 3],
        axis: [f64; 3],
        angle_rad: f64,
    },
}

/// Creates linear or polar copies of one part as a single revision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArrayParts {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Part to copy.
    #[serde(with = "crate::view::identity")]
    pub source: ElementId,
    /// Number of copies to make; a linear array takes one distance per copy.
    pub count: usize,
    /// Label to use for copies when supplied.
    pub name: Option<String>,
    /// Linear or angular step between neighbouring copies.
    #[serde(with = "Step")]
    pub step: ArrayStep,
    /// Operation identity of this logical array (canonical UUIDv7 text). The client mints it
    /// once and resubmits it unchanged after an uncertain outcome: the ledger then resolves the
    /// retry as a replay of the committed operation. `None` mints one here, so every call is
    /// its own operation and a lost reply cannot be resolved.
    pub op: Option<String>,
}

/// Deterministic identity of one array copy: a UUIDv7 hashed from the operation identity and
/// the copy's ordinal (the derivation pattern of `steel::engine::copy`). A resubmitted operation
/// rebuilds the same copies, so its command fingerprint matches the one the ledger accepted and
/// `array_elements` replays the operation instead of writing again. The version and variant bits
/// are forced before the check, so the refusal is unreachable and means only that a derived
/// identity could not be formed.
fn array_copy_id(operation: &Uuid7, ordinal: usize) -> Result<Uuid7, Refusal> {
    let mut seed = Vec::with_capacity(64);
    seed.extend_from_slice(b"BeamCraft/T03/ArrayCopyId/v1\0");
    seed.extend_from_slice(operation.as_bytes());
    seed.extend_from_slice(&(ordinal as u64).to_le_bytes());
    let refused = || Refusal::new(ErrorCode::InvalidId, "a copy identity could not be derived");
    let digest = Sha256::digest(&seed).map_err(|_| refused())?;
    let mut bytes = [0u8; 16];
    for (out, value) in bytes.iter_mut().zip(digest.as_bytes()) {
        *out = *value;
    }
    if let Some(slot) = bytes.get_mut(6) {
        *slot = (*slot & 0x0f) | 0x70;
    }
    if let Some(slot) = bytes.get_mut(8) {
        *slot = (*slot & 0x3f) | 0x80;
    }
    Uuid7::from_bytes(bytes).map_err(|_| refused())
}

/// Creates an array of parts in the isolated model worker and returns the number created.
pub fn array_parts_at(
    worker: &Path,
    request: ArrayParts,
    control: &Control,
) -> Result<usize, Failure> {
    let count = request.count;
    match exchange(worker, Request::ArrayParts(request), Some(control))? {
        (Reply::ArrayCreated { copies }, bundle) if copies == count && bundle.is_empty() => {
            Ok(copies)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit(request: ArrayParts) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    // The client's operation identity survives a lost reply; a fresh one makes every call its
    // own operation.
    let op = match request.op.as_deref() {
        Some(text) => Uuid7::parse(text).map_err(|_| {
            Refusal::new(
                ErrorCode::InvalidId,
                "the operation identity is not a canonical UUIDv7",
            )
        })?,
        None => fresh_id()?,
    };
    let new_ids = array_ids(request.count, |ordinal| {
        Ok(ElementId::from_uuid(array_copy_id(&op, ordinal)?))
    })?;
    let mut context = super::element::mutation_context(request.actor.as_deref())?;
    context.op_id = OpId::from_uuid(op);
    let command = ArrayElements {
        source_id: request.source,
        name: request.name,
        step: request.step,
        new_ids,
    };
    let change = array_elements(
        &store,
        &ArrayRequest {
            op_id: context.op_id,
            revision_id: context.revision_id,
            actor: context.actor,
            project: context.project,
            workspace: context.workspace,
            command,
        },
        &mut NoFault,
    )?;
    Ok((
        Reply::ArrayCreated {
            copies: change.elements.len(),
        },
        Vec::new(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operation(text: &str) -> Uuid7 {
        Uuid7::parse(text).unwrap()
    }

    #[test]
    fn copy_ids_derive_deterministically_from_the_operation() {
        let op = operation("019a7bf0-0000-7000-8000-00000000e001");
        let other = operation("019a7bf0-0000-7000-8000-00000000e002");
        assert_eq!(
            array_copy_id(&op, 0).unwrap(),
            array_copy_id(&op, 0).unwrap()
        );
        assert_ne!(
            array_copy_id(&op, 0).unwrap(),
            array_copy_id(&op, 1).unwrap()
        );
        assert_ne!(
            array_copy_id(&op, 0).unwrap(),
            array_copy_id(&other, 0).unwrap()
        );
        assert_ne!(array_copy_id(&op, 0).unwrap(), op);
    }
}
