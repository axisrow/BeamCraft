// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{UpdateRequest, Updated, contour_base_changed, update_element_pinned};
use crate::CommandContext;
use crate::plate::inspect;
use beamcraft_host::revision::{CommitHook, RevisionStore};
use beamcraft_model::{ErrorCode, digest::ContentDigest, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use steel::engine::contour_edit;
use steel::model::command::{CornerTreatment, ElementPatch, PlatePatch, UpdateElement};

/// Edits to the ordered vertices, edges and corners of an authored plate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ContourEdit {
    /// Moves one vertex in the plate's local plane.
    MoveVertex {
        /// Vertex index in the authored contour.
        vertex: usize,
        /// Destination in local millimetres.
        to: [f64; 2],
    },
    /// Inserts a sharp vertex on an edge.
    InsertVertex {
        /// Index of the edge's first vertex.
        edge: usize,
        /// New point in local millimetres.
        at: [f64; 2],
    },
    /// Removes a vertex and its treatment.
    DeleteVertex {
        /// Vertex index in the authored contour.
        vertex: usize,
    },
    /// Changes the treatment of a corner.
    SetCorner {
        /// Vertex index in the authored contour.
        vertex: usize,
        /// New treatment. An absent value restores the sharp corner.
        #[serde(with = "optional_treatment")]
        treatment: Option<CornerTreatment>,
    },
    /// Changes several corner treatments in a single contour update.
    SetCorners {
        /// Vertex indices in the authored contour.
        vertices: Vec<usize>,
        /// New treatment. An absent value restores the sharp corner.
        #[serde(with = "optional_treatment")]
        treatment: Option<CornerTreatment>,
    },
    /// Updates several corner outlines while retaining the saved offsets of each treated corner.
    SetCornerOutlines {
        /// Vertex indices in the authored contour.
        vertices: Vec<usize>,
        /// New outline. An absent value clears the corner treatment.
        #[serde(with = "optional_treatment")]
        treatment: Option<CornerTreatment>,
    },
    /// Moves both endpoints of an edge by the same displacement.
    MoveEdge {
        /// Index of the edge's first vertex.
        edge: usize,
        /// Displacement in local millimetres.
        delta: [f64; 2],
    },
}

/// Combines an outline with the offsets of an existing corner treatment.
pub fn corner_with_saved_offsets(
    treatment: Option<CornerTreatment>,
    saved: Option<CornerTreatment>,
) -> Option<CornerTreatment> {
    let (style, dimensions, _) = treatment?.components();
    let offsets = saved.map_or([0.0; 2], |saved| saved.components().2);
    CornerTreatment::new(style, dimensions, offsets)
}

mod optional_treatment {
    use super::CornerTreatment;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use steel::model::command::CornerStyle;

    #[derive(Serialize, Deserialize)]
    #[serde(remote = "CornerTreatment")]
    enum Treatment {
        Chamfer {
            d1_mm: f64,
            d2_mm: f64,
        },
        Round {
            radius_mm: f64,
        },
        Profile {
            #[serde(with = "crate::part_view::CornerStyleWire")]
            style: CornerStyle,
            dimensions_mm: [f64; 2],
            offsets_mm: [f64; 2],
        },
    }

    #[derive(Serialize, Deserialize)]
    #[serde(transparent)]
    struct Value(#[serde(with = "Treatment")] CornerTreatment);

    pub fn serialize<S: Serializer>(
        value: &Option<CornerTreatment>,
        writer: S,
    ) -> Result<S::Ok, S::Error> {
        value.map(Value).serialize(writer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        reader: D,
    ) -> Result<Option<CornerTreatment>, D::Error> {
        Ok(Option::<Value>::deserialize(reader)?.map(|value| value.0))
    }
}

/// Resolves a contour edit against a verified revision and publishes it as one shape update.
/// An expected manifest protects positions in the contour selected from a viewport snapshot.
pub fn edit_contour(
    store: &RevisionStore,
    context: &CommandContext,
    id: ElementId,
    edit: &ContourEdit,
    expected: Option<ContentDigest>,
    hook: &mut dyn CommitHook,
) -> Result<Updated, Refusal> {
    let inspection = inspect(store)?;
    let manifest = inspection.revision.manifest_digest;
    if expected.is_some_and(|expected| manifest != expected) {
        return Err(contour_base_changed());
    }
    let authored = if let Some(record) = inspection.plates.iter().find(|p| p.authored.id == id) {
        &record.authored
    } else if let Some(record) = inspection
        .unsupported_plates
        .iter()
        .find(|p| p.authored.id == id)
    {
        &record.authored
    } else if inspection
        .members
        .iter()
        .any(|member| member.authored.id == id)
    {
        return Err(Refusal::new(
            ErrorCode::UnsupportedProperty,
            "only plates have a contour",
        ));
    } else {
        return Err(Refusal::new(
            ErrorCode::NotFound,
            "the element is not in the head revision",
        ));
    };
    let points = &authored.contour_points_mm;
    let corners = &authored.corners;
    let (points, corners) = match *edit {
        ContourEdit::MoveVertex { vertex, to } => {
            contour_edit::move_vertex(points, corners, vertex, to)
        }
        ContourEdit::MoveEdge { edge, delta } => {
            contour_edit::move_edge(points, corners, edge, delta)
        }
        ContourEdit::InsertVertex { edge, at } => {
            contour_edit::insert_vertex(points, corners, edge, at)
        }
        ContourEdit::DeleteVertex { vertex } => {
            contour_edit::delete_vertex(points, corners, vertex)
        }
        ContourEdit::SetCorner { vertex, treatment } => {
            contour_edit::set_corner(points, corners, vertex, treatment)
        }
        ContourEdit::SetCorners {
            ref vertices,
            treatment,
        }
        | ContourEdit::SetCornerOutlines {
            ref vertices,
            treatment,
        } => {
            if vertices.len() > points.len() {
                return Err(Refusal::new(
                    ErrorCode::LimitExceeded,
                    "too many selected contour corners",
                ));
            }
            let mut corners = corners.clone();
            for &vertex in vertices {
                let treatment = if matches!(edit, ContourEdit::SetCornerOutlines { .. }) {
                    let saved = corners.iter().find(|corner| corner.vertex == vertex);
                    corner_with_saved_offsets(treatment, saved.map(|corner| corner.treatment))
                } else {
                    treatment
                };
                (_, corners) = contour_edit::set_corner(points, &corners, vertex, treatment)?;
            }
            Ok((points.clone(), corners))
        }
    }?;
    let request = UpdateRequest {
        op_id: context.op_id,
        revision_id: context.revision_id,
        actor: context.actor.clone(),
        project: context.project,
        workspace: context.workspace,
        command: UpdateElement {
            target_id: id,
            patch: ElementPatch {
                plate: PlatePatch {
                    contour_points_mm: Some(points),
                    corners: Some(corners),
                    ..PlatePatch::default()
                },
                ..ElementPatch::default()
            },
        },
    };
    // Draft batches already bind every publication to the draft's own base and generation.
    let expected = (!session::draft::is_open()).then_some(manifest);
    update_element_pinned(store, &request, expected, &Default::default(), hook)
}
