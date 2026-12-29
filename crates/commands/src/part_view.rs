// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Model properties read from a verified revision.

use crate::catalog::{Level, Revision, level_choices};
use crate::plate::Inspection;
use crate::worker::EdgeChamfer;
use beamcraft_model::{ErrorCode, digest::ContentDigest, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use steel::model::command::{CornerStyle, CornerTreatment, PlateSide, SectionPlacement};

const MAX_LEVEL_CHOICES: usize = 4096;

/// A pinned material or section definition.
#[derive(Debug, Serialize, Deserialize)]
pub struct Definition {
    /// Full content digest.
    pub digest: String,
    /// Authored display name when present.
    pub name: Option<String>,
}

/// Which definition another linked part shares with this one.
#[derive(Debug, Serialize, Deserialize)]
pub struct SharedDefinition {
    /// Element that defines the linked part.
    #[serde(with = "crate::view::identity")]
    pub owner: ElementId,
    /// How many parts link to the definition, including its own part.
    pub part_count: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CornerStyle")]
pub(crate) enum CornerStyleWire {
    Sharp,
    Chamfer,
    Round,
    Arc,
    ArcPoint,
    Square,
    SquareParallel,
    LineArc,
}

/// Authored treatment at a contour vertex.
#[derive(Debug, Serialize, Deserialize)]
pub enum Treatment {
    /// A bevel with its two offsets in millimetres.
    Chamfer([f64; 2]),
    /// A round with its radius in millimetres.
    Round(f64),
    /// Outline shape and independent offsets of the plate faces.
    Profile {
        /// Outline shape.
        #[serde(with = "CornerStyleWire")]
        style: CornerStyle,
        /// Edge distances or radius.
        dimensions_mm: [f64; 2],
        /// Upper and lower face offsets.
        offsets_mm: [f64; 2],
    },
}

/// An editable contour of a flat plate.
#[derive(Debug, Serialize, Deserialize)]
pub struct Contour {
    /// Authored local contour points in millimetres.
    pub points: Vec<[f64; 3]>,
    /// Vertex index and treatment of each authored corner.
    pub corners: Vec<(usize, Treatment)>,
}

/// Section position of a straight member.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectionPosition {
    /// Position across the width.
    pub plane: String,
    /// Extra offset across the width in millimetres.
    pub plane_offset_mm: f64,
    /// Position through the section depth.
    pub depth: String,
    /// Extra offset through the depth in millimetres.
    pub depth_offset_mm: f64,
    /// Offset of the start face along the member axis in millimetres.
    pub start_offset_mm: f64,
    /// Offset of the end face along the member axis in millimetres.
    pub end_offset_mm: f64,
}

impl From<SectionPlacement> for SectionPosition {
    fn from(placement: SectionPlacement) -> Self {
        Self {
            plane: placement.plane.as_str().into(),
            plane_offset_mm: placement.plane_offset_mm,
            depth: placement.depth.as_str().into(),
            depth_offset_mm: placement.depth_offset_mm,
            start_offset_mm: placement.start_offset_mm,
            end_offset_mm: placement.end_offset_mm,
        }
    }
}

/// Displayable geometry and authored handles of an evaluated part.
#[derive(Debug, Serialize, Deserialize)]
pub enum Geometry {
    /// Plate dimensions and optional grips.
    Plate {
        /// Plate width and length in millimetres.
        size_mm: [f64; 2],
        /// Plate thickness in millimetres.
        thickness_mm: f64,
        /// Where thickness is laid off from the plate plane.
        thickness_side: String,
        /// Editable when the contour has no bends.
        contour: Option<Contour>,
    },
    /// Beam or column dimensions and optional straight-axis handles.
    Member {
        /// Beam or column kind token.
        kind: String,
        /// Profile pinned by the member.
        profile: Definition,
        /// Section width and height in millimetres.
        section_mm: [f64; 2],
        /// Endpoints of a straight member, in millimetres.
        endpoints_mm: Option<[[f64; 3]; 2]>,
        /// Rotation about the axis in radians, if authored.
        roll_rad: Option<f64>,
        /// Placement of the section relative to the axis, if authored.
        section_placement: Option<SectionPosition>,
    },
}

/// Current values and freshness of any stored quantity records.
#[derive(Debug, Serialize, Deserialize)]
pub struct Quantities {
    /// Net volume in cubic millimetres.
    pub volume_mm3: f64,
    /// Volume computation status.
    pub volume_status: String,
    /// Volume freshness when a stored record is tracked.
    pub stored_volume_freshness: Option<String>,
    /// Rounded net mass for engineering reports, in kilograms.
    pub mass_kg: Option<f64>,
    /// Mass computation status.
    pub mass_status: String,
    /// Mass freshness when a stored record is tracked.
    pub stored_mass_freshness: Option<String>,
    /// Material density used for the mass, in kg/m3.
    pub density_kg_m3: Option<f64>,
}

/// One cut, fitting, chamfer or hole of a part, as stored on it (Apibim-com/BeamCraft#851).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fabrication {
    /// Record identity: the `--operation-id` of `update-cut`, `remove-cut` and `remove-hole`.
    pub operation_id: String,
    /// `plane` for plane records (cuts by plane or line, fittings, end chamfers, split ends),
    /// `chamfer` for a chamfer along an edge and `groove` for the groove of a weld;
    /// `hole`, `polygon_cut` or `part_cut` for through records.
    pub kind: String,
    /// The ordinal its faces carry (`cut:f.p<n>` for a plane record, `cut:f.e<n>` for a
    /// chamfer or groove, `cut:f.h<n>` else).
    pub ordinal: u16,
    /// A plane record's point, normal and kept side, in the part's own frame.
    pub plane: Option<([f64; 3], [f64; 3], bool)>,
    /// A chamfer along an edge, in the part's own frame.
    pub chamfer: Option<EdgeChamfer>,
    /// The weld that made and alone changes a groove.
    pub weld: Option<String>,
}

impl Fabrication {
    /// Whether this is a cut record of the part (a plane, a chamfer or a groove) rather than a
    /// through record.
    pub fn is_cut(&self) -> bool {
        matches!(self.kind.as_str(), "plane" | "chamfer" | "groove")
    }
}

fn cut_records(cuts: &[steel::model::command::CutRecord]) -> impl Iterator<Item = Fabrication> {
    cuts.iter().map(|cut| Fabrication {
        operation_id: cut.operation_id.to_string(),
        kind: match &cut.edge {
            None => "plane",
            Some(edge) if edge.owner.is_none() => "chamfer",
            Some(_) => "groove",
        }
        .into(),
        ordinal: cut.ordinal,
        plane: cut.edge.is_none().then_some((
            cut.point_mm,
            cut.normal,
            cut.keep == steel::model::command::KeepSide::Positive,
        )),
        chamfer: EdgeChamfer::of(cut),
        weld: cut
            .edge
            .as_ref()
            .and_then(|edge| edge.owner)
            .map(|weld| weld.to_string()),
    })
}

fn through_record(operation_id: String, kind: &str, ordinal: usize) -> Fabrication {
    Fabrication {
        operation_id,
        kind: kind.into(),
        ordinal: u16::try_from(ordinal).unwrap_or(u16::MAX),
        plane: None,
        chamfer: None,
        weld: None,
    }
}

/// Properties of one part pinned to an accepted revision.
#[derive(Debug, Serialize, Deserialize)]
pub struct Part {
    /// Identity of the part.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Verified revision the reading describes.
    pub revision: Revision,
    /// Element label.
    pub name: String,
    /// Authored part class.
    pub class: i32,
    /// World translation in millimetres.
    pub translation_mm: [f64; 3],
    /// Placement rotation in X/Y/Z/W order.
    pub orientation_xyzw: [f64; 4],
    /// Pinned material, if authored.
    pub material: Option<Definition>,
    /// Assigned level, if any.
    pub level: Option<String>,
    /// Available levels at the same revision.
    pub levels: Vec<Level>,
    /// Linked part information when the part shares a definition.
    pub shared_definition: Option<SharedDefinition>,
    /// Geometry and the authored parameters for it.
    pub geometry: Geometry,
    /// Values and freshness reported by the verified evaluation.
    pub quantities: Quantities,
    /// The part's cuts, fittings, chamfers and holes, in record order.
    pub fabrication: Vec<Fabrication>,
}

/// A mass at the shared display precision of the properties panel and CLI reports.
pub fn display_kg(kg: f64) -> f64 {
    let rounded = (kg * 100.0).round() / 100.0;
    // A real, non-zero mass is still reported when it falls below the display precision.
    if rounded == 0.0 && kg != 0.0 {
        kg
    } else {
        rounded
    }
}

/// The display name of a pinned definition, when authored.
pub fn definition_name(inspection: &Inspection, digest: ContentDigest) -> Option<&str> {
    inspection.definitions.get(&digest)?.display_name()
}

fn definition(inspection: &Inspection, digest: ContentDigest) -> Definition {
    Definition {
        digest: digest.to_string(),
        name: definition_name(inspection, digest).map(str::to_owned),
    }
}

/// Reports the owner and size of a linked group when a part shares its definition.
pub fn shared_definition(
    inspection: &Inspection,
    id: ElementId,
) -> Result<Option<SharedDefinition>, Refusal> {
    let count = match inspection.instances.group_size(id) {
        Ok(count) => count,
        Err(error) if error.code == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if count <= 1 {
        return Ok(None);
    }
    Ok(Some(SharedDefinition {
        owner: inspection.instances.definition(id)?,
        part_count: count,
    }))
}

/// Projects the accepted part into the fields needed for editing and inspection.
pub fn read(inspection: &Inspection, id: ElementId) -> Result<Part, Refusal> {
    let (name, class, placement, material, geometry, quantities, fabrication) = if let Some(plate) =
        inspection
            .plates
            .iter()
            .find(|plate| plate.authored.id == id)
    {
        let authored = &plate.authored;
        let contour =
            (authored.bends.is_empty() && authored.contour_points_mm.len() >= 3).then(|| Contour {
                points: authored.contour_points_mm.clone(),
                corners: authored
                    .corners
                    .iter()
                    .map(|corner| {
                        let treatment = match corner.treatment {
                            CornerTreatment::Chamfer { d1_mm, d2_mm } => {
                                Treatment::Chamfer([d1_mm, d2_mm])
                            }
                            CornerTreatment::Round { radius_mm } => Treatment::Round(radius_mm),
                            CornerTreatment::Profile {
                                style,
                                dimensions_mm,
                                offsets_mm,
                            } => Treatment::Profile {
                                style,
                                dimensions_mm,
                                offsets_mm,
                            },
                        };
                        (corner.vertex, treatment)
                    })
                    .collect(),
            });
        (
            &authored.name,
            authored.class,
            authored.placement,
            authored.material,
            Geometry::Plate {
                size_mm: [plate.body.width_mm, plate.body.length_mm],
                thickness_mm: plate.body.thickness_mm,
                thickness_side: authored
                    .thickness_side
                    .unwrap_or(PlateSide::Top)
                    .as_str()
                    .into(),
                contour,
            },
            &plate.quantities,
            cut_records(&authored.cuts)
                .chain(authored.hole_records.iter().map(|record| {
                    through_record(
                        record.operation_id.to_string(),
                        record.kind.as_str(),
                        record.ordinal,
                    )
                }))
                .collect::<Vec<_>>(),
        )
    } else if let Some(member) = inspection
        .members
        .iter()
        .find(|member| member.authored.id == id)
    {
        let authored = &member.authored;
        (
            &authored.name,
            authored.class,
            authored.placement,
            authored.material,
            Geometry::Member {
                kind: authored.kind.as_str().into(),
                profile: definition(inspection, authored.profile),
                section_mm: [member.body.width_mm, member.body.height_mm],
                endpoints_mm: authored.axis_points_mm.as_slice().try_into().ok(),
                roll_rad: authored.roll_rad,
                section_placement: authored.section_placement.map(SectionPosition::from),
            },
            &member.quantities,
            cut_records(&authored.cuts)
                .chain(authored.hole_records.iter().map(|record| {
                    through_record(
                        record.operation_id.to_string(),
                        record.kind.as_str(),
                        record.ordinal,
                    )
                }))
                .collect::<Vec<_>>(),
        )
    } else {
        return Err(Refusal::new(
            ErrorCode::NotFound,
            "the properties editor reads only plates and straight members; this kind has no details to show",
        ));
    };
    let levels: Vec<_> = level_choices(inspection)
        .take(MAX_LEVEL_CHOICES + 1)
        .collect();
    if levels.len() > MAX_LEVEL_CHOICES {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "the model has too many levels for the properties panel",
        ));
    }
    let report = inspection.quantities.get(&id);
    Ok(Part {
        id,
        revision: (&inspection.revision).into(),
        name: name.clone(),
        class,
        translation_mm: placement.translation_mm,
        orientation_xyzw: placement.orientation_xyzw,
        material: material.map(|digest| definition(inspection, digest)),
        level: inspection
            .levels
            .level_of(&id)
            .map(|level| level.to_string()),
        levels,
        shared_definition: shared_definition(inspection, id)?,
        geometry,
        fabrication,
        quantities: Quantities {
            volume_mm3: quantities.volume_mm3,
            volume_status: quantities.volume_status.as_str().into(),
            stored_volume_freshness: report.map(|r| r.assessment.volume.as_str().into()),
            mass_kg: quantities.mass_kg.map(display_kg),
            mass_status: quantities.mass_status.as_str().into(),
            stored_mass_freshness: report.map(|r| r.assessment.mass.as_str().into()),
            density_kg_m3: quantities.density_kg_m3,
        },
    })
}
