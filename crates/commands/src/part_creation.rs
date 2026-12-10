// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Typed placement of native plates, beams and columns.

use crate::catalog::Revision;
use crate::library::{
    CreationResolution, Namespace, Resolution, bind_for_creation, project_library_chain,
};
use crate::member::{CreateMemberRequest, create_member};
use crate::part_view::SectionPosition;
use crate::plate::CreateRequest;
use crate::plate_draft::{CreatedDraft, create_plate_draft};
use crate::project::creation::fresh_id;
use beamcraft_engine::coordinate::{self, AxisLock};
use beamcraft_engine::work_plane::WorkPlane;
use beamcraft_host::revision::{NoFault, RevisionStore};
use beamcraft_host::storage::BlobStore;
use beamcraft_model::ErrorCode;
use beamcraft_model::command::Placement;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use session::pipeline::host_uuid;
use std::path::{Path, PathBuf};
use steel::engine::command::{Quantities, QuantityStatus, origin_rectangle_contour};
use steel::model::command::{
    CreatePlate, CreateStraightMember, MemberKind, PlateSide, SectionDepthPosition,
    SectionPlacement, SectionPlanePosition,
};

/// A rectangular plate by its dimensions or a picked contour on a work plane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Outline {
    /// A rectangle at the origin of the placement.
    Rectangle {
        /// Size along its local X axis in millimetres.
        width_mm: f64,
        /// Size along its local Y axis in millimetres.
        length_mm: f64,
    },
    /// Bounded coordinate expression for the authored points.
    Contour(String),
}

/// The origin and axes of the construction plane.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Plane {
    /// Model-space origin in millimetres.
    pub origin_mm: [f64; 3],
    /// Local X in model space.
    pub x: [f64; 3],
    /// Local Y in model space.
    pub y: [f64; 3],
}

impl From<WorkPlane> for Plane {
    fn from(plane: WorkPlane) -> Self {
        Self {
            origin_mm: plane.origin(),
            x: plane.x(),
            y: plane.y(),
        }
    }
}

impl Plane {
    pub(crate) fn admitted(self) -> Result<WorkPlane, Refusal> {
        Ok(WorkPlane::new(self.origin_mm, self.x, self.y)?)
    }
}

/// The kind of a straight member a form can place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StraightKind {
    /// Beam.
    Beam,
    /// Column.
    Column,
}

impl StraightKind {
    /// Display and public command token.
    pub fn as_str(self) -> &'static str {
        MemberKind::from(self).as_str()
    }
}

impl From<StraightKind> for MemberKind {
    fn from(kind: StraightKind) -> Self {
        match kind {
            StraightKind::Beam => Self::Beam,
            StraightKind::Column => Self::Column,
        }
    }
}

/// A pinned section or a named section selected from the environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    /// The full content digest of a pinned definition.
    Pinned(String),
    /// Designation that the current project catalogue resolves.
    Named(String),
}

/// Straight member parameters supplied by the modelling form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Member {
    /// Beam or column kind.
    pub kind: StraightKind,
    /// Start point coordinate expression.
    pub start: String,
    /// End point coordinate expression, relative to the admitted start if requested.
    pub end: String,
    /// Axis lock in the active plane's coordinates.
    pub axis_lock: String,
    /// The chosen section.
    pub profile: Profile,
    /// Rotation about the member's local axis in radians.
    pub roll_rad: Option<f64>,
    /// Placement rotation in X/Y/Z/W order, if entered explicitly.
    pub orientation_xyzw: Option<[f64; 4]>,
    /// Section placement terms when authored.
    pub position: Option<SectionPosition>,
}

/// Plate or straight member input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    /// A plate.
    Plate {
        /// Authored outline.
        outline: Outline,
        /// Thickness in millimetres.
        thickness_mm: f64,
        /// Thickness placement token, omitted for the top side.
        thickness_side: Option<String>,
    },
    /// A straight member.
    Member(Member),
}

/// A new part, authored in the current model or workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewPart {
    /// Store in which its revision will be committed.
    pub store: PathBuf,
    /// Author identity when the window has an active profile.
    pub actor: Option<String>,
    /// Authored label, or the default name for the shape.
    pub name: Option<String>,
    /// Authored part class.
    pub class: i32,
    /// Pinned material definition, if selected.
    pub material: Option<String>,
    /// Construction plane when active.
    pub plane: Option<Plane>,
    /// The part's geometric input.
    pub shape: Shape,
}

/// The result of a committed native creation.
#[derive(Debug, Serialize, Deserialize)]
pub struct CreatedPart {
    /// New element's identity.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Accepted element label.
    pub name: String,
    /// Digest of the evaluated body when the part has one.
    pub mesh_digest: Option<String>,
    /// Current volume in mm3 when computed.
    pub volume_mm3: Option<f64>,
    /// Revision containing the part.
    pub revision: Revision,
    /// Whether the stored operation was replayed.
    pub replayed: bool,
}

/// Reads a contour expression with two or three coordinates per point.
pub fn parse_contour(text: &str) -> Result<Vec<[f64; 3]>, Refusal> {
    if text.split(';').take(1025).count() > 1024 {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "more than 1024 contour points",
        ));
    }
    text.split(';')
        .map(|pair| {
            let bad = || Refusal::invalid("a contour point is not two or three numbers");
            let mut parts = pair.split(',').map(|v| v.trim().parse::<f64>());
            let mut next = || parts.next().transpose().map_err(|_| bad());
            let (x, y, z) = (next()?, next()?, next()?);
            match (x, y, z, next()?) {
                (Some(x), Some(y), None, None) => Ok([x, y, 0.0]),
                (Some(x), Some(y), Some(z), None) => Ok([x, y, z]),
                _ => Err(bad()),
            }
        })
        .collect()
}

/// Admits a full definition digest.
pub fn digest_option(text: &str) -> Result<ContentDigest, Refusal> {
    text.parse::<ContentDigest>()
        .map_err(|_| Refusal::invalid("a digest is not 64 lower-case hexadecimal characters"))
}

pub(crate) fn section_position(input: &SectionPosition) -> Result<SectionPlacement, Refusal> {
    Ok(SectionPlacement {
        plane: SectionPlanePosition::parse(&input.plane)
            .ok_or_else(|| Refusal::invalid("section plane is left, centre or right"))?,
        plane_offset_mm: input.plane_offset_mm,
        depth: SectionDepthPosition::parse(&input.depth)
            .ok_or_else(|| Refusal::invalid("section depth is front, centre or back"))?,
        depth_offset_mm: input.depth_offset_mm,
        start_offset_mm: input.start_offset_mm,
        end_offset_mm: input.end_offset_mm,
    })
}

fn volume(quantities: &Quantities) -> Option<f64> {
    (quantities.volume_status == QuantityStatus::Current).then_some(quantities.volume_mm3)
}

pub(crate) fn resolve_profile(
    store: &RevisionStore,
    root: &Path,
    actor: Option<&str>,
    profile: &Profile,
) -> Result<ContentDigest, Refusal> {
    let name = match profile {
        Profile::Named(name) => name,
        Profile::Pinned(digest) => return digest_option(digest),
    };
    let resolution = bind_for_creation(
        store,
        Namespace::Profile,
        name,
        None,
        || project_library_chain(root, None),
        || actor.map(host_uuid).transpose(),
    )?;
    match resolution {
        CreationResolution::Accepted(digest) => Ok(digest),
        CreationResolution::Lookup(Resolution::Found(found)) => Ok(found.digest),
        CreationResolution::Lookup(Resolution::NotFound) => Err(Refusal::new(
            ErrorCode::NotFound,
            "no profile definition in the head or in any library of the lookup has this name",
        )),
        CreationResolution::Lookup(Resolution::Ambiguous(_)) => Err(Refusal::invalid(
            "the name matches more than one definition; use a unique name or the digest",
        )),
    }
}

/// Admits the placement and calls the ordinary model creation pipeline.
pub fn create(request: &NewPart) -> Result<CreatedPart, Refusal> {
    let blobs = BlobStore::new(&request.store)
        .map_err(|error| Refusal::new(error.code(), "store root is not usable"))?;
    let store = RevisionStore::new(blobs);
    let plane = request.plane.map(Plane::admitted).transpose()?;
    let new_id = ElementId::from_uuid(fresh_id()?);
    let op_id = OpId::from_uuid(fresh_id()?);
    let revision_id = RevisionId::from_uuid(fresh_id()?);
    let actor = match request.actor.as_deref() {
        Some(id) => host_uuid(id)?,
        None => host_uuid(&fresh_id()?.to_string())?,
    };
    let project = ProjectId::from_uuid(fresh_id()?);
    let workspace = WorkspaceId::from_uuid(fresh_id()?);
    let material = request.material.as_deref().map(digest_option).transpose()?;
    match &request.shape {
        Shape::Plate {
            outline,
            thickness_mm,
            thickness_side,
        } => {
            let contour = match outline {
                Outline::Rectangle {
                    width_mm,
                    length_mm,
                } => origin_rectangle_contour(*width_mm, *length_mm)?,
                Outline::Contour(text) => {
                    coordinate::normalize_contour_winding(&parse_contour(text)?)?
                }
            };
            let side = thickness_side
                .as_deref()
                .map(|value| {
                    PlateSide::parse(value).ok_or_else(|| {
                        Refusal::invalid("--thickness-side is top, middle or bottom")
                    })
                })
                .transpose()?;
            let placement = plane
                .map(WorkPlane::placement)
                .transpose()?
                .unwrap_or(Placement::IDENTITY);
            let created = create_plate_draft(
                &store,
                &CreateRequest {
                    op_id,
                    revision_id,
                    actor,
                    project,
                    workspace,
                    command: CreatePlate {
                        new_id,
                        name: request.name.as_deref().unwrap_or("Plate").to_owned(),
                        class: request.class,
                        contour_points_mm: contour,
                        thickness_mm: *thickness_mm,
                        thickness_side: side,
                        corners: Vec::new(),
                        placement,
                        material_digest: material,
                        holes_mm: Vec::new(),
                    },
                },
                &mut NoFault,
            )?;
            match created {
                CreatedDraft::Evaluated(created) => Ok(CreatedPart {
                    id: created.plate.authored.id,
                    name: created.plate.authored.name,
                    mesh_digest: Some(created.plate.body.solid.digest().to_string()),
                    volume_mm3: volume(&created.plate.quantities),
                    revision: (&created.revision).into(),
                    replayed: created.replayed,
                }),
                CreatedDraft::Unsupported(created) => Ok(CreatedPart {
                    id: created.plate.authored.id,
                    name: created.plate.authored.name,
                    mesh_digest: None,
                    volume_mm3: None,
                    revision: (&created.revision).into(),
                    replayed: created.replayed,
                }),
            }
        }
        Shape::Member(member) => {
            if plane.is_some() && member.orientation_xyzw.is_some() {
                return Err(Refusal::invalid(
                    "a work plane conflicts with an explicit orientation",
                ));
            }
            let resolve = |text: &str, reference, lock| {
                plane.map_or_else(
                    || coordinate::resolve(text, reference, lock),
                    |plane| plane.resolve_coordinate(text, reference, lock),
                )
            };
            let start = resolve(&member.start, [0.0; 3], AxisLock::None)?;
            let end = resolve(&member.end, start, AxisLock::parse(&member.axis_lock)?)?;
            let axis_points_mm = match plane {
                Some(plane) => [plane.to_world(start)?, plane.to_world(end)?],
                None => [start, end],
            };
            let kind = MemberKind::from(member.kind);
            let created = create_member(
                &store,
                &CreateMemberRequest {
                    op_id,
                    revision_id,
                    actor,
                    project,
                    workspace,
                    command: CreateStraightMember {
                        new_id,
                        kind,
                        name: request.name.as_deref().unwrap_or(kind.as_str()).to_owned(),
                        class: request.class,
                        axis_points_mm,
                        profile_digest: resolve_profile(
                            &store,
                            &request.store,
                            request.actor.as_deref(),
                            &member.profile,
                        )?,
                        placement: Placement {
                            orientation_xyzw: member
                                .orientation_xyzw
                                .unwrap_or(Placement::IDENTITY.orientation_xyzw),
                            ..Placement::IDENTITY
                        },
                        roll_rad: member.roll_rad,
                        section_placement: member
                            .position
                            .as_ref()
                            .map(section_position)
                            .transpose()?,
                        material_digest: material,
                    },
                },
                &mut NoFault,
            )?;
            Ok(CreatedPart {
                id: created.member.authored.id,
                name: created.member.authored.name,
                mesh_digest: Some(created.member.body.solid.digest().to_string()),
                volume_mm3: volume(&created.member.quantities),
                revision: (&created.revision).into(),
                replayed: created.replayed,
            })
        }
    }
}
