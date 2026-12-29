// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, unknown_outcome};
use crate::cut::{
    A13Command, A13Request, CutRequest, RemoveCutRequest, a13_record, chamfer_edge_record,
    cut_by_plane_record, part_placement, remove_cut_record, update_cut_record,
};
use crate::hole::{AddHoleRequest, RemoveHoleRequest, add_hole_command, remove_hole_command};
use crate::project::creation::fresh_id;
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::command::CommandError;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::engine::bolt::{to_local_point, to_local_vector};
use steel::model::command::{
    AddHole, CombineParts, CutByLine, CutByPart, CutByPlane, FitEndToLine, FitEndToPart,
    HoleExtent, HoleSpec, KeepSide, MemberHole, RemoveCut, RemoveHole, SplitPart,
};
use steel::model::edge_cut::{ChamferEdge, EdgeEnd, EdgeShape};

#[derive(Serialize, Deserialize)]
#[serde(remote = "KeepSide")]
enum Half {
    Positive,
    Negative,
}

/// A cutting or splitting plane and the material retained by the target.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CuttingPlane {
    /// A point on the plane in world millimetres.
    pub point_mm: [f64; 3],
    /// World normal pointing toward the positive half-space.
    pub normal: [f64; 3],
    /// Side of the plane retained by the target.
    #[serde(with = "Half")]
    pub keep: KeepSide,
}

/// A polygon cut as picked in the window, all in world coordinates: the prism of the polygon
/// along the sight direction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CuttingPolygon {
    /// The polygon's points, millimetres, in picking order.
    pub points_mm: Vec<[f64; 3]>,
    /// The sight direction the polygon is swept along.
    pub axis: [f64; 3],
}

/// A line cut as picked in the window, all in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CuttingLine {
    /// First point of the line, millimetres.
    pub point_a_mm: [f64; 3],
    /// Second point of the line, millimetres.
    pub point_b_mm: [f64; 3],
    /// The sight direction: the cutting plane contains the line and this direction.
    pub axis: [f64; 3],
    /// Any point on the side of the plane to remove, millimetres.
    pub remove_mm: [f64; 3],
}

impl CuttingLine {
    /// The half to keep: the one away from the point to remove.
    fn keep(&self) -> Result<KeepSide, Refusal> {
        let d: [f64; 3] = std::array::from_fn(|i| {
            self.point_b_mm.get(i).copied().unwrap_or(0.0)
                - self.point_a_mm.get(i).copied().unwrap_or(0.0)
        });
        let [dx, dy, dz] = d;
        let [ax, ay, az] = self.axis;
        let [rx, ry, rz] = self.remove_mm;
        let [px, py, pz] = self.point_a_mm;
        let side = (dy * az - dz * ay) * (rx - px)
            + (dz * ax - dx * az) * (ry - py)
            + (dx * ay - dy * ax) * (rz - pz);
        if side > 0.0 {
            Ok(KeepSide::Negative)
        } else if side < 0.0 {
            Ok(KeepSide::Positive)
        } else {
            Err(Refusal::from(CommandError::new(
                ErrorCode::InvalidArgument,
                "cut_by_line",
                "pick a point clearly to one side of the cutting line",
            )))
        }
    }
}

/// A fitting line as picked in the window, in world coordinates: the end is trimmed at the plane
/// through the line and the sight direction, keeping the part's middle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FittingLine {
    /// First point of the line, millimetres.
    pub point_a_mm: [f64; 3],
    /// Second point of the line, millimetres.
    pub point_b_mm: [f64; 3],
    /// The sight direction: the plane contains the line and this direction.
    pub axis: [f64; 3],
}

/// A chamfer along one straight edge of a part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeChamfer {
    /// Where the chamfer starts and ends on the edge, millimetres.
    pub points_mm: [[f64; 3]; 2],
    /// The outward normal of the face the first distance is measured on; without it the part
    /// decides.
    pub first_face: Option<[f64; 3]>,
    /// The shape: `straight`, `round`, `hollow` or `square`.
    pub shape: String,
    /// How far the chamfer reaches from the edge along the first and the second face.
    pub distances_mm: [f64; 2],
    /// How it ends at each point, `full`, `straight` or `bevelled`, and the length a bevelled
    /// end runs out over.
    pub ends: [(String, f64); 2],
}

impl EdgeChamfer {
    /// The chamfer a cut record holds, in the part's own frame. `None` for any other cut and for
    /// the groove of a weld.
    pub fn of(record: &steel::model::command::CutRecord) -> Option<Self> {
        let edge = record.edge.as_ref().filter(|edge| edge.owner.is_none())?;
        // Out of the first face: square to the direction in it, away from the second face.
        let (first, second) = (record.normal, edge.across);
        let lean: f64 = first.iter().zip(second).map(|(a, b)| a * b).sum();
        let [fx, fy, fz] = first;
        let [sx, sy, sz] = second;
        Some(Self {
            points_mm: [record.point_mm, edge.end_mm],
            first_face: Some([lean * fx - sx, lean * fy - sy, lean * fz - sz]),
            shape: edge.shape.as_str().into(),
            distances_mm: edge.distances_mm(),
            ends: edge.ends.map(|end| (end.as_str().into(), end.run_out_mm())),
        })
    }

    /// The command that puts this chamfer, given in the frame of the part, on it.
    fn command(&self, target_id: ElementId, operation_id: OpId) -> Result<ChamferEdge, Refusal> {
        let unknown = |field| CommandError::new(ErrorCode::InvalidArgument, field, "unknown token");
        let end = |(kind, length): &(String, f64)| {
            EdgeEnd::parse(kind, *length).ok_or_else(|| unknown("ends"))
        };
        let [start, stop] = &self.ends;
        Ok(ChamferEdge {
            target_id,
            operation_id,
            points_mm: self.points_mm,
            first_face: self.first_face,
            shape: EdgeShape::parse(&self.shape).ok_or_else(|| unknown("shape"))?,
            distances_mm: self.distances_mm,
            ends: [end(start)?, end(stop)?],
        })
    }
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
    /// Cuts the target along a picked line.
    CutLine(CuttingLine),
    /// Cuts the target with the prism of a picked polygon.
    CutPolygon(CuttingPolygon),
    /// Chamfers an edge of the target between two picked points.
    ChamferEdge(EdgeChamfer),
    /// Gives a chamfer other values, in the part's own frame.
    UpdateChamfer {
        /// The record to change.
        #[serde(serialize_with = "write_op", deserialize_with = "read_op")]
        operation_id: OpId,
        /// The chamfer as it shall be.
        chamfer: EdgeChamfer,
    },
    /// Fits the target's end to a picked line.
    FitLine(FittingLine),
    /// Authors one new hole.
    AddHole(HoleInput),
    /// Replaces a plane record (cut, fitting, chamfer) with a plane in the part's own frame.
    UpdateCut {
        /// The record to replace.
        #[serde(serialize_with = "write_op", deserialize_with = "read_op")]
        operation_id: OpId,
        /// The new plane, part-local millimetres (as the record stores it).
        plane: CuttingPlane,
    },
    /// Removes a plane record (cut, fitting, chamfer).
    RemoveCut(#[serde(serialize_with = "write_op", deserialize_with = "read_op")] OpId),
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
    let placement = || part_placement(&store, &context.project, &context.workspace, target_id);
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
                PartFabrication::Split { name, plane } => {
                    let frame = placement()?;
                    A13Command::Split(SplitPart {
                        target_id,
                        operation_id,
                        new_id: ElementId::from_uuid(fresh_id()?),
                        new_name: name,
                        point_mm: to_local_point(&frame, plane.point_mm),
                        normal: to_local_vector(&frame, plane.normal),
                        keep: plane.keep,
                    })
                }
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
        FabricationEdit::CutPolygon(polygon) => {
            let command = crate::cut::polygon_cut_command(
                &store,
                &context.project,
                &context.workspace,
                target_id,
                OpId::from_uuid(fresh_id()?),
                &polygon.points_mm,
                polygon.axis,
            )?;
            let change = a13_record(
                &store,
                &A13Request {
                    op_id: context.op_id,
                    revision_id: context.revision_id,
                    actor: context.actor,
                    project: context.project,
                    workspace: context.workspace,
                    command: A13Command::Polygon(command),
                },
                &mut NoFault,
            )?;
            (change.revision, change.replayed)
        }
        FabricationEdit::CutLine(line) => {
            let keep = line.keep()?;
            let frame = placement()?;
            let command = A13Command::Line(CutByLine {
                target_id,
                operation_id: OpId::from_uuid(fresh_id()?),
                point_a_mm: to_local_point(&frame, line.point_a_mm),
                point_b_mm: to_local_point(&frame, line.point_b_mm),
                axis: to_local_vector(&frame, line.axis),
                keep,
            });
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
        FabricationEdit::FitLine(line) => {
            let frame = placement()?;
            let command = A13Command::FitLine(FitEndToLine {
                target_id,
                operation_id: OpId::from_uuid(fresh_id()?),
                point_a_mm: to_local_point(&frame, line.point_a_mm),
                point_b_mm: to_local_point(&frame, line.point_b_mm),
                axis: to_local_vector(&frame, line.axis),
            });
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
        FabricationEdit::ChamferEdge(mut chamfer) => {
            let frame = placement()?;
            chamfer.points_mm = chamfer.points_mm.map(|p| to_local_point(&frame, p));
            chamfer.first_face = chamfer.first_face.map(|n| to_local_vector(&frame, n));
            let command = chamfer.command(target_id, OpId::from_uuid(fresh_id()?))?;
            let change = chamfer_edge_record(&store, &context, &command, false, &mut NoFault)?;
            (change.revision, change.replayed)
        }
        FabricationEdit::UpdateChamfer {
            operation_id,
            chamfer,
        } => {
            let command = chamfer.command(target_id, operation_id)?;
            let change = chamfer_edge_record(&store, &context, &command, true, &mut NoFault)?;
            (change.revision, change.replayed)
        }
        FabricationEdit::CutPlane(plane) => {
            let frame = placement()?;
            let command = CutByPlane {
                target_id,
                operation_id: OpId::from_uuid(fresh_id()?),
                point_mm: to_local_point(&frame, plane.point_mm),
                normal: to_local_vector(&frame, plane.normal),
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
        FabricationEdit::UpdateCut {
            operation_id,
            plane,
        } => {
            let change = update_cut_record(
                &store,
                &CutRequest {
                    op_id: context.op_id,
                    revision_id: context.revision_id,
                    actor: context.actor,
                    project: context.project,
                    workspace: context.workspace,
                    command: CutByPlane {
                        target_id,
                        operation_id,
                        point_mm: plane.point_mm,
                        normal: plane.normal,
                        keep: plane.keep,
                    },
                },
                &mut NoFault,
            )?;
            (change.revision, change.replayed)
        }
        FabricationEdit::RemoveCut(operation_id) => {
            let change = remove_cut_record(
                &store,
                &RemoveCutRequest {
                    op_id: context.op_id,
                    revision_id: context.revision_id,
                    actor: context.actor,
                    project: context.project,
                    workspace: context.workspace,
                    command: RemoveCut {
                        target_id,
                        operation_id,
                    },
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
