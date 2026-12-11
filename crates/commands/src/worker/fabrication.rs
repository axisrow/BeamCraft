// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, unknown_outcome};
use crate::cut::{A13Command, A13Request, CutRequest, a13_record, cut_by_plane_record};
use crate::hole::{AddHoleRequest, RemoveHoleRequest, add_hole_command, remove_hole_command};
use crate::project::creation::fresh_id;
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::id::{ElementId, OpId};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::model::command::{
    AddHole, CombineParts, CutByPart, CutByPlane, FitEndToPart, HoleExtent, HoleSpec, KeepSide,
    MemberHole, RemoveHole, SplitPart,
};

#[derive(Serialize, Deserialize)]
#[serde(remote = "KeepSide")]
enum Half {
    Positive,
    Negative,
}

/// A cutting or splitting plane and the material retained by the target.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CuttingPlane {
    /// A point on the plane in millimetres.
    pub point_mm: [f64; 3],
    /// Normal pointing toward the positive half-space.
    pub normal: [f64; 3],
    /// Side of the plane retained by the target.
    #[serde(with = "Half")]
    pub keep: KeepSide,
}

/// One through-hole in a plate or member.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum HoleInput {
    /// Round hole in a member's axis frame.
    MemberRound {
        /// Point on the hole's axis.
        point_mm: [f64; 3],
        /// Direction through the member.
        direction: [f64; 3],
        /// Diameter in millimetres.
        diameter_mm: f64,
    },
    /// Round hole in the plate's local plane.
    PlateRound {
        /// Centre in millimetres.
        centre_mm: [f64; 2],
        /// Diameter in millimetres.
        diameter_mm: f64,
    },
    /// Rectangle in the plate's local plane.
    PlateRectangle {
        /// Lower corner in millimetres.
        corner_mm: [f64; 2],
        /// Width and height in millimetres.
        dimensions_mm: [f64; 2],
    },
}

impl From<HoleInput> for HoleSpec {
    fn from(hole: HoleInput) -> Self {
        match hole {
            HoleInput::MemberRound {
                point_mm,
                direction,
                diameter_mm,
            } => Self::Member(MemberHole {
                axis_point_mm: point_mm,
                axis_direction: direction,
                extent: HoleExtent::Through,
                diameter_mm,
            }),
            HoleInput::PlateRound {
                centre_mm,
                diameter_mm,
            } => Self::Round {
                centre_mm,
                diameter_mm,
            },
            HoleInput::PlateRectangle {
                corner_mm,
                dimensions_mm: [width_mm, height_mm],
            } => Self::Rectangle {
                corner_mm,
                width_mm,
                height_mm,
            },
        }
    }
}

/// Fabrication using another part or splitting the selected part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PartFabrication {
    /// Fits the target to the indicated plate.
    Fit(#[serde(with = "crate::view::identity")] ElementId),
    /// Cuts the target with the indicated plate.
    Cut(#[serde(with = "crate::view::identity")] ElementId),
    /// Splits the target and labels the other half.
    Split {
        /// Label of the new part.
        name: String,
        /// Plane separating the two parts.
        plane: CuttingPlane,
    },
    /// Combines the indicated part into the target.
    Combine(#[serde(with = "crate::view::identity")] ElementId),
}

/// A requested fabrication operation on the selected part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FabricationEdit {
    /// Fits, cuts, splits or combines one or two parts.
    Part(PartFabrication),
    /// Cuts the target by a plane.
    CutPlane(CuttingPlane),
    /// Authors one new hole.
    AddHole(HoleInput),
    /// Removes the hole with the supplied record identity.
    RemoveHole(#[serde(serialize_with = "write_op", deserialize_with = "read_op")] OpId),
}

fn write_op<S: Serializer>(id: &OpId, writer: S) -> Result<S::Ok, S::Error> {
    writer.serialize_str(&id.to_string())
}

fn read_op<'de, D: Deserializer<'de>>(reader: D) -> Result<OpId, D::Error> {
    OpId::parse(&String::deserialize(reader)?).map_err(serde::de::Error::custom)
}

/// Edits fabrication records or parts through the isolated model worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FabricatePart {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Part to alter, or survivor of a combination.
    #[serde(with = "crate::view::identity")]
    pub target: ElementId,
    /// Requested operation.
    pub edit: FabricationEdit,
}

/// Applies fabrication through the same verified revisions as the CLI commands.
pub fn fabricate_part_at(
    worker: &Path,
    request: FabricatePart,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let id = request.target;
    match exchange(
        worker,
        Request::FabricatePart(Box::new(request)),
        Some(control),
    )? {
        (Reply::PartFabricated(change), bundle) if change.id == id && bundle.is_empty() => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit(request: FabricatePart) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let target_id = request.target;
    let (revision, replayed) = match request.edit {
        FabricationEdit::Part(edit) => {
            let operation_id = OpId::from_uuid(fresh_id()?);
            let command = match edit {
                PartFabrication::Fit(tool_id) => A13Command::Fit(FitEndToPart {
                    target_id,
                    operation_id,
                    tool_id,
                }),
                PartFabrication::Cut(tool_id) => A13Command::Part(CutByPart {
                    target_id,
                    operation_id,
                    tool_id,
                }),
                PartFabrication::Split { name, plane } => A13Command::Split(SplitPart {
                    target_id,
                    operation_id,
                    new_id: ElementId::from_uuid(fresh_id()?),
                    new_name: name,
                    point_mm: plane.point_mm,
                    normal: plane.normal,
                    keep: plane.keep,
                }),
                PartFabrication::Combine(consumed_id) => A13Command::Combine(CombineParts {
                    survivor_id: target_id,
                    consumed_id,
                    operation_id,
                }),
            };
            let change = a13_record(
                &store,
                &A13Request {
                    op_id: context.op_id,
                    revision_id: context.revision_id,
                    actor: context.actor,
                    project: context.project,
                    workspace: context.workspace,
                    command,
                },
                &mut NoFault,
            )?;
            (change.revision, change.replayed)
        }
        FabricationEdit::CutPlane(plane) => {
            let command = CutByPlane {
                target_id,
                operation_id: OpId::from_uuid(fresh_id()?),
                point_mm: plane.point_mm,
                normal: plane.normal,
                keep: plane.keep,
            };
            let change = cut_by_plane_record(
                &store,
                &CutRequest {
                    op_id: context.op_id,
                    revision_id: context.revision_id,
                    actor: context.actor,
                    project: context.project,
                    workspace: context.workspace,
                    command,
                },
                &mut NoFault,
            )?;
            (change.revision, change.replayed)
        }
        FabricationEdit::AddHole(input) => {
            let command = AddHole {
                target_id,
                operation_id: context.op_id,
                hole: input.into(),
            };
            let change = add_hole_command(
                &store,
                &AddHoleRequest {
                    op_id: context.op_id,
                    revision_id: context.revision_id,
                    actor: context.actor,
                    project: context.project,
                    workspace: context.workspace,
                    command,
                },
                &mut NoFault,
            )?;
            (change.revision, change.replayed)
        }
        FabricationEdit::RemoveHole(operation_id) => {
            let command = RemoveHole {
                target_id,
                operation_id,
            };
            let change = remove_hole_command(
                &store,
                &RemoveHoleRequest {
                    op_id: context.op_id,
                    revision_id: context.revision_id,
                    actor: context.actor,
                    project: context.project,
                    workspace: context.workspace,
                    command,
                },
                &mut NoFault,
            )?;
            (change.revision, change.replayed)
        }
    };
    Ok((
        Reply::PartFabricated(ChangedElement {
            id: target_id,
            revision: (&revision).into(),
            replayed,
        }),
        Vec::new(),
    ))
}
