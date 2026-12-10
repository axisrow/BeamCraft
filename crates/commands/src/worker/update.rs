// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::element::mutation_context;
use super::{ChangedElement, Failure, Reply, Request, exchange, unknown_outcome};
use crate::edit::{UpdateRequest, update_element};
use crate::part_creation::{Profile, digest_option, resolve_profile, section_position};
use crate::part_view::SectionPosition;
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::id::ElementId;
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::model::command::{ElementPatch, MemberPatch, PlatePatch, PlateSide, UpdateElement};

/// An explicit change to a property that may be absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Replace<T> {
    /// Clear the authored property.
    Clear,
    /// Set the property to this value.
    Set(T),
}

/// Changed properties of a plate, beam or column.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Properties {
    /// New name.
    pub name: Option<String>,
    /// New class.
    pub class: Option<i32>,
    /// Material assignment to change.
    pub material: Option<Replace<String>>,
    /// Level assignment to change.
    pub level: Option<Replace<String>>,
    /// New placement translation in model millimetres.
    pub translation_mm: Option<[f64; 3]>,
    /// Offset from the current placement in model millimetres.
    pub move_mm: Option<[f64; 3]>,
    /// New plate thickness in millimetres.
    pub thickness_mm: Option<f64>,
    /// New plate thickness side.
    pub thickness_side: Option<String>,
    /// Authored contour points in plate-local millimetres.
    pub contour_points_mm: Option<Vec<[f64; 3]>>,
    /// Selected section for a member.
    pub profile: Option<Profile>,
    /// Member roll in radians.
    pub roll_rad: Option<f64>,
    /// New member axis points in element-local millimetres.
    pub axis_points_mm: Option<Vec<[f64; 3]>>,
    /// Whole on-axis section placement.
    pub section: Option<SectionPosition>,
}

/// Replaces only the supplied properties of the selected part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdatePart {
    /// Store edited by the window.
    pub store: PathBuf,
    /// Selected part.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Acting profile when the user supplied one.
    pub actor: Option<String>,
    /// Property values to change.
    pub properties: Properties,
}

/// Submits a property edit to the model worker.
pub fn update_part_at(
    executable: &Path,
    request: UpdatePart,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let id = request.id;
    match exchange(
        executable,
        Request::UpdatePart(Box::new(request)),
        Some(control),
    )? {
        (Reply::UpdatedElement(change), bundle) if change.id == id && bundle.is_empty() => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn update(request: UpdatePart) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = mutation_context(request.actor.as_deref())?;
    let input = request.properties;
    let material = match input.material.as_ref() {
        None => None,
        Some(Replace::Clear) => Some(None),
        Some(Replace::Set(digest)) => Some(Some(digest_option(digest)?)),
    };
    let level = match input.level.as_ref() {
        None => None,
        Some(Replace::Clear) => Some(None),
        Some(Replace::Set(text)) => {
            Some(Some(ElementId::parse(text).map_err(|error| Refusal {
                rule_id: Some("DV-BASE-001"),
                code: error.code(),
                message: "identity is not a full canonical UUIDv7",
            })?))
        }
    };
    let thickness_side = input
        .thickness_side
        .as_deref()
        .map(|token| {
            PlateSide::parse(token)
                .ok_or_else(|| Refusal::invalid("--thickness-side is top, middle or bottom"))
        })
        .transpose()?;
    let profile = input
        .profile
        .as_ref()
        .map(|selection| {
            resolve_profile(&store, &request.store, request.actor.as_deref(), selection)
        })
        .transpose()?;
    let command = UpdateElement {
        target_id: request.id,
        patch: ElementPatch {
            name: input.name,
            class: input.class,
            material,
            level,
            translation_mm: input.translation_mm,
            move_mm: input.move_mm,
            plate: PlatePatch {
                thickness_mm: input.thickness_mm,
                thickness_side,
                contour_points_mm: input.contour_points_mm,
                ..PlatePatch::default()
            },
            member: MemberPatch {
                profile,
                roll_rad: input.roll_rad,
                axis_points_mm: input.axis_points_mm,
                section_placement: input.section.as_ref().map(section_position).transpose()?,
            },
            ..ElementPatch::default()
        },
    };
    let change = update_element(
        &store,
        &UpdateRequest {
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
        Reply::UpdatedElement(ChangedElement {
            id: request.id,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}
