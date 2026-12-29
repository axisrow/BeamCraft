// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! T03 for a selection: parts moved, turned or mirrored together as one revision.
//!
//! Every part is one `update-element` with a relative patch inside one batch. A bolt or hole
//! group whose connected parts all take part keeps its identity: it stands aside while the parts
//! change one by one, then its row is carried by the same transform and its holes are cut again.
//! A group that also joins a part outside the selection follows the rules of a single edit
//! (`bolt::follow_moved_part`), and so do the welds.

use crate::CommandContext;
use crate::batch::BatchSession;
use crate::bolt::{BoltGroupView, bolt_groups, is_bolt, update_bolt_group};
use crate::copy::derived_selection_uuid;
use crate::edit::{UpdateRequest, update_element_beside};
use crate::plate::{decode, prior_op_with, replay_summary};
use beamcraft_engine::solid::rotate_vector;
use beamcraft_host::control::{Cancellation, Control};
use beamcraft_host::revision::{CommitHook, CommitOutcome, NoFault, RevisionStore};
use beamcraft_layer_engine::Reader;
use beamcraft_model::command::{CommandError, Placement};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, RevisionId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use session::pipeline::{
    RevisionSummary, control, has_head, host_uuid, integrity, load_base, open_base, summarize,
};
use std::collections::BTreeSet;
use steel::engine::transaction::PriorOp;
use steel::engine::transform::rotate_placement;
use steel::model::command::{
    BoltGroupInputs, ElementMirror, ElementPatch, ElementRotate, UpdateBoltGroup, UpdateElement,
};

#[derive(Serialize, Deserialize)]
#[serde(remote = "ElementRotate")]
struct RotateWire {
    pivot_mm: [f64; 3],
    axis: [f64; 3],
    angle_rad: f64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ElementMirror")]
struct MirrorWire {
    point_mm: [f64; 3],
    normal: [f64; 3],
}

/// One transform shared by every element of a selection, in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum SelectionTransform {
    /// A displacement in millimetres.
    Move([f64; 3]),
    /// A rotation about a world axis.
    Rotate(#[serde(with = "RotateWire")] ElementRotate),
    /// A mirror image about a world plane.
    Mirror(#[serde(with = "MirrorWire")] ElementMirror),
}

impl SelectionTransform {
    /// Admits the transform's own numbers.
    pub fn validate(&self) -> Result<(), CommandError> {
        match self {
            Self::Move(offset) if offset.iter().any(|v| !v.is_finite()) => Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "move",
                "value is not finite",
            )),
            Self::Move(_) => Ok(()),
            Self::Rotate(rotate) => rotate.validate(),
            Self::Mirror(mirror) => mirror.validate(),
        }
    }

    /// The patch of one part.
    pub(crate) fn patch(&self) -> ElementPatch {
        let mut patch = ElementPatch::default();
        match *self {
            Self::Move(offset) => patch.move_mm = Some(offset),
            Self::Rotate(rotate) => patch.rotate = Some(rotate),
            Self::Mirror(mirror) => patch.mirror = Some(mirror),
        }
        patch
    }

    /// The image of a world point.
    pub fn point(&self, [x, y, z]: [f64; 3]) -> Result<[f64; 3], CommandError> {
        match self {
            Self::Move([dx, dy, dz]) => Ok([x + dx, y + dy, z + dz]),
            Self::Rotate(rotate) => Ok(rotate_placement(
                &Placement {
                    translation_mm: [x, y, z],
                    ..Placement::IDENTITY
                },
                rotate,
            )?
            .translation_mm),
            Self::Mirror(mirror) => {
                mirror.validate()?;
                let [px, py, pz] = mirror.point_mm;
                let [mx, my, mz] = reflect([x - px, y - py, z - pz], mirror.normal);
                Ok([mx + px, my + py, mz + pz])
            }
        }
    }

    /// The image of a world direction.
    fn vector(&self, vector: [f64; 3]) -> Result<[f64; 3], CommandError> {
        match self {
            Self::Move(_) => Ok(vector),
            Self::Rotate(rotate) => {
                let turned = rotate_placement(&Placement::IDENTITY, rotate)?;
                Ok(rotate_vector(vector, turned.orientation_xyzw))
            }
            Self::Mirror(mirror) => Ok(reflect(vector, mirror.normal)),
        }
    }

    /// The inputs of a bolt or hole group whose parts have all been transformed.
    ///
    /// The group's frame is right-handed (`y = z x x`), so its mirror image has `y` the other way
    /// round: the values measured along `y` and the turn about the row change sign.
    pub(crate) fn carry_group(&self, inputs: &mut BoltGroupInputs) -> Result<(), CommandError> {
        inputs.point1_mm = self.point(inputs.point1_mm)?;
        inputs.point2_mm = self.point(inputs.point2_mm)?;
        inputs.plane_normal_mm = self.vector(inputs.plane_normal_mm)?;
        if matches!(self, Self::Mirror(_)) {
            inputs.on_plane_mm = -inputs.on_plane_mm;
            inputs.rotation_rad = -inputs.rotation_rad;
            inputs.row_spacings_mm.reverse();
        }
        Ok(())
    }
}

/// A direction reflected in the plane with this normal, which is not zero.
fn reflect([x, y, z]: [f64; 3], [nx, ny, nz]: [f64; 3]) -> [f64; 3] {
    let k = 2.0 * (x * nx + y * ny + z * nz) / (nx * nx + ny * ny + nz * nz);
    [x - k * nx, y - k * ny, z - k * nz]
}

/// Inputs of one [`transform_selection`] call.
#[derive(Debug, Clone)]
pub struct TransformSelection {
    /// The operation: the retry key of the whole selection.
    pub context: CommandContext,
    /// The parts, in selection order. Bolt groups and welds named beside parts are skipped: they
    /// follow the parts they join.
    pub ids: Vec<ElementId>,
    /// The transform every part takes.
    pub transform: SelectionTransform,
}

/// Result of [`transform_selection`].
#[derive(Debug, Clone, PartialEq)]
pub struct Transformed {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The transformed parts, in selection order.
    pub parts: Vec<ElementId>,
    /// The bolt and hole groups carried whole.
    pub bolt_groups: Vec<ElementId>,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
}

/// Whether every one of these commands was carried by a batch that is still the head: a relative
/// transform cannot be recognised from the state it produced, so its retry is decided from
/// history. A known operation with other content is `OP_ID_REUSE`.
pub(crate) fn replayed_batch(
    store: &RevisionStore,
    head: &Option<beamcraft_host::revision::Revision>,
    commands: &[(OpId, ContentDigest)],
) -> Result<Option<RevisionSummary>, Refusal> {
    let mut summary = None;
    let mut unseen = 0_usize;
    for (op, fingerprint) in commands {
        let op = host_uuid(&op.to_string())?;
        let (prior, recorded) = prior_op_with(store, &op, || Ok(*fingerprint))?;
        match prior {
            PriorOp::Unseen => unseen += 1,
            PriorOp::Accepted { fingerprint: seen } => {
                let current = head
                    .as_ref()
                    .map(|revision| revision.info().revision().as_str());
                let still_head = recorded
                    .as_ref()
                    .is_some_and(|(revision, ..)| Some(revision.as_str()) == current);
                if seen != *fingerprint || !still_head {
                    return Err(op_reuse());
                }
                summary = Some(replay_summary(head, recorded)?);
            }
        }
    }
    match summary {
        Some(_) if unseen > 0 => Err(op_reuse()),
        summary => Ok(summary),
    }
}

fn op_reuse() -> Refusal {
    CommandError::new(
        ErrorCode::OpIdReuse,
        "op_id",
        "operation id was accepted with different content",
    )
    .into()
}

/// Moves, turns or mirrors the selected parts and publishes them as one revision, or replays the
/// operation. A refusal of any part refuses the selection and writes nothing.
pub fn transform_selection(
    store: &RevisionStore,
    request: &TransformSelection,
    hook: &mut dyn CommitHook,
) -> Result<Transformed, Refusal> {
    request.transform.validate()?;
    if request.ids.len() > beamcraft_engine::limits::MAX_ELEMENTS {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "the selection exceeds the model element limit",
        ));
    }
    let context = &request.context;
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    if !has_head(&head) {
        return Err(crate::copy::not_found());
    }
    let base_request = open_base(&base)?;
    let definitions = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        decode(&reader, &opened, &control)?.definitions
    };
    let mut seen = BTreeSet::new();
    let mut parts = Vec::new();
    for id in &request.ids {
        if seen.insert(*id)
            && !is_bolt(&base_request, id, &control)?
            && !crate::weld::is_weld(&base_request, id, &control)?
        {
            parts.push(*id);
        }
    }
    if parts.is_empty() {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "select at least one part to transform",
        ));
    }
    let selected: BTreeSet<ElementId> = parts.iter().copied().collect();
    let groups: Vec<BoltGroupView> = bolt_groups(store)?
        .into_iter()
        .filter(|g| !g.parts.is_empty() && g.parts.iter().all(|p| selected.contains(p)))
        .collect();
    let carried: BTreeSet<ElementId> = groups.iter().map(|g| g.id).collect();
    let group_ids: Vec<ElementId> = carried.iter().copied().collect();

    let step = |tag: &str, index: usize| -> Result<CommandContext, Refusal> {
        let id = |what: &str| {
            derived_selection_uuid(context.op_id, format!("{tag}_{what}").as_bytes(), index)
        };
        Ok(CommandContext {
            op_id: OpId::from_uuid(id("op")?),
            revision_id: RevisionId::from_uuid(id("rev")?),
            ..context.clone()
        })
    };
    let edits = parts
        .iter()
        .enumerate()
        .map(|(index, id)| {
            Ok((
                step("transform", index)?,
                UpdateElement {
                    target_id: *id,
                    patch: request.transform.patch(),
                },
            ))
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    let commands = edits
        .iter()
        .map(|(context, command)| Ok((context.op_id, command.content_fingerprint()?)))
        .collect::<Result<Vec<_>, Refusal>>()?;
    if let Some(revision) = replayed_batch(store, &head, &commands)? {
        return Ok(Transformed {
            replayed: true,
            parts,
            bolt_groups: group_ids,
            revision,
        });
    }

    let owned = if session::draft::is_open() {
        None
    } else {
        let mut batch = BatchSession::new(store);
        batch.open()?;
        Some(batch)
    };
    for (context, command) in edits {
        update_element_beside(
            store,
            &UpdateRequest {
                op_id: context.op_id,
                revision_id: context.revision_id,
                actor: context.actor,
                project: context.project,
                workspace: context.workspace,
                command,
            },
            &carried,
            &mut NoFault,
        )?;
    }
    for (index, group) in groups.iter().enumerate() {
        let definition = group
            .spec
            .fastener
            .map(|digest| {
                definitions.get(&digest).ok_or_else(|| {
                    integrity("a committed bolt group's fastener definition is missing")
                })
            })
            .transpose()?;
        let mut inputs = group
            .spec
            .stored_inputs(group.parts.clone(), &definitions)?;
        request.transform.carry_group(&mut inputs)?;
        update_bolt_group(
            store,
            &step("group", index)?,
            &UpdateBoltGroup {
                target_id: group.id,
                name: None,
                inputs,
            },
            definition,
            &mut NoFault,
        )?;
    }
    let (replayed, revision) = commit_owned(store, owned, context, hook)?;
    Ok(Transformed {
        replayed,
        parts,
        bolt_groups: group_ids,
        revision,
    })
}

/// Publishes a batch this operation opened; inside a caller's batch the draft stands for it.
fn commit_owned(
    store: &RevisionStore,
    owned: Option<BatchSession<'_>>,
    context: &CommandContext,
    hook: &mut dyn CommitHook,
) -> Result<(bool, RevisionSummary), Refusal> {
    let Some(mut batch) = owned else {
        let (_, draft) = load_base(store, &context.project, &context.workspace)?;
        return Ok((
            false,
            RevisionSummary {
                revision_id: context.revision_id.to_string(),
                manifest_digest: draft.digest,
                sequence: 0,
                details: None,
            },
        ));
    };
    let control = Control::new(Some(120_000), Cancellation::default())
        .map_err(|error| Refusal::new(error.code, error.message()))?;
    let committed = batch.commit(context.op_id, &context.revision_id, &control, hook)?;
    Ok((
        matches!(committed.committed.outcome, CommitOutcome::Replayed),
        summarize(&committed.committed.info),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn points_and_directions_follow_each_transform() {
        let near = |a: [f64; 3], b: [f64; 3]| {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9), "{a:?}");
        };
        let turn = SelectionTransform::Rotate(ElementRotate {
            pivot_mm: [100.0, 0.0, 0.0],
            axis: [0.0, 0.0, 2.0],
            angle_rad: core::f64::consts::FRAC_PI_2,
        });
        near(turn.point([200.0, 0.0, 5.0]).unwrap(), [100.0, 100.0, 5.0]);
        near(turn.vector([1.0, 0.0, 0.0]).unwrap(), [0.0, 1.0, 0.0]);
        let mirror = SelectionTransform::Mirror(ElementMirror {
            point_mm: [100.0, 0.0, 0.0],
            normal: [3.0, 0.0, 0.0],
        });
        near(mirror.point([250.0, 7.0, 5.0]).unwrap(), [-50.0, 7.0, 5.0]);
        near(mirror.vector([1.0, 1.0, 0.0]).unwrap(), [-1.0, 1.0, 0.0]);
        let shift = SelectionTransform::Move([1.0, 2.0, 3.0]);
        near(shift.point([1.0; 3]).unwrap(), [2.0, 3.0, 4.0]);
        near(shift.vector([1.0; 3]).unwrap(), [1.0; 3]);
    }
}
