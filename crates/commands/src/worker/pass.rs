// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The directional pass of a bent plate (A10, upstream #769 item 6a) through the isolated
//! model worker: the native bench sends the part, the pass line and its sizes as typed
//! values, and one verified revision authors one ordinary hole record per flat portion the
//! pass cuts, exactly as the CLI's `cut-by-pass` does.

use super::{Failure, Reply, Request, exchange, unknown_outcome};
use crate::bend::{CutByPassRequest, cut_by_pass_record};
use crate::project::creation::fresh_id;
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::id::{ElementId, OpId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::model::command::CutByPass;

/// The directional pass the native bench requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CutPassEdit {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// The bent plate to drill.
    #[serde(with = "crate::view::identity")]
    pub target: ElementId,
    /// Where the pass starts, element-local millimetres.
    pub point_mm: [f64; 3],
    /// The direction the pass runs along, element-local; normalized before the command.
    pub direction: [f64; 3],
    /// How far the pass reaches from its start, millimetres.
    pub depth_mm: f64,
    /// The diameter of the round pass, millimetres.
    pub diameter_mm: f64,
}

/// One flat portion the pass cut, as the CLI reply lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PassPortion {
    /// The flat run, counted from zero across the blank.
    pub portion: usize,
    /// Identity of the hole record the portion took.
    pub operation_id: String,
    /// The hole's centre on the developed blank, element-local millimetres.
    pub centre_mm: [f64; 2],
}

/// The committed pass: the drilled plate, its revision and the portions cut.
#[derive(Debug, Serialize, Deserialize)]
pub struct PassCut {
    /// The drilled plate.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// The revision that holds the result.
    pub revision: crate::catalog::Revision,
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The portions the pass cut, in the order it met them; empty for a replay.
    pub portions: Vec<PassPortion>,
}

/// Authors the directional pass through the same verified revision as the CLI command.
pub fn cut_by_pass_at(
    worker: &Path,
    request: CutPassEdit,
    control: &Control,
) -> Result<PassCut, Failure> {
    let target = request.target;
    match exchange(worker, Request::CutByPass(Box::new(request)), Some(control))? {
        (Reply::PassCut(cut), bundle) if cut.id == target && bundle.is_empty() => Ok(cut),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit(request: CutPassEdit) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    // The engine takes a unit direction; the bench sends a line, so normalize it here, as the
    // CLI normalizes `--direction`.
    let squared = request.direction.iter().map(|v| v * v).sum::<f64>();
    if !squared.is_finite() || squared <= 0.0 {
        return Err(Refusal::new(
            beamcraft_model::ErrorCode::InvalidArgument,
            "the pass direction is a non-zero vector",
        ));
    }
    let norm = squared.sqrt();
    let command = CutByPass {
        target_id: request.target,
        operation_id: OpId::from_uuid(fresh_id()?),
        point_mm: request.point_mm,
        direction: request.direction.map(|v| v / norm),
        depth_mm: request.depth_mm,
        diameter_mm: request.diameter_mm,
    };
    let result = cut_by_pass_record(
        &store,
        &CutByPassRequest {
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
        Reply::PassCut(PassCut {
            id: request.target,
            revision: (&result.revision).into(),
            replayed: result.replayed,
            portions: result
                .holes
                .iter()
                .map(|hole| PassPortion {
                    portion: hole.portion,
                    operation_id: hole.operation_id.to_string(),
                    centre_mm: hole.centre_mm,
                })
                .collect(),
        }),
        Vec::new(),
    ))
}
