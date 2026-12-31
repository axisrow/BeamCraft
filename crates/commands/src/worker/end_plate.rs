// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, malformed, unknown_outcome};
use beamcraft_host::control::Control;
use beamcraft_host::revision::NoFault;
use beamcraft_model::{ErrorCode, digest::ContentDigest, id::ElementId, record::RecordPayload};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Discover persistent end_plate_v1 records or resolve one unambiguous selection.
#[derive(Debug, Serialize, Deserialize)]
pub enum EndPlateQuery {
    /// All owners in the displayed model, without selecting the first match.
    Catalog,
    /// The record explicitly chosen in the catalog.
    Owner(#[serde(with = "crate::view::identity")] ElementId),
    /// Every picked ID must be a bound role of the same owner.
    Selection(#[serde(with = "crate::view::identity::list")] Vec<ElementId>),
}

/// Read-only properties of one end plate. The owner is never a bolt edit target in the window.
#[derive(Debug, Serialize, Deserialize)]
pub struct EndPlateView {
    /// Persistent record identity.
    #[serde(with = "crate::view::identity")]
    pub owner: ElementId,
    /// Display label, never used for matching.
    pub name: String,
    /// Single owned rib, read only for a detailed query.
    pub rib: Option<RibSize>,
    /// Supporting column.
    #[serde(with = "crate::view::identity")]
    pub column: ElementId,
    /// Connected beam.
    #[serde(with = "crate::view::identity")]
    pub beam: ElementId,
    /// Driven plate.
    #[serde(with = "crate::view::identity")]
    pub plate: ElementId,
    /// Workshop weld.
    #[serde(with = "crate::view::identity")]
    pub weld: ElementId,
    /// Drilling pattern.
    #[serde(with = "crate::view::identity")]
    pub group: ElementId,
    /// Stored longitudinal intervals, in millimetres.
    pub spacings_mm: Vec<f64>,
    /// Single transverse interval, in millimetres.
    pub gauge_mm: f64,
}

/// Read one verified manifest through the isolated worker. No placement or regeneration.
pub fn end_plates_at(
    worker: &Path,
    store: PathBuf,
    manifest: ContentDigest,
    query: EndPlateQuery,
    control: &Control,
) -> Result<Vec<EndPlateView>, Failure> {
    let request = Request::EndPlates {
        store,
        manifest,
        query,
    };
    match exchange(worker, request, Some(control))? {
        (Reply::EndPlates(rows), bundle) if bundle.is_empty() => Ok(rows),
        _ => Err(malformed()),
    }
}

const MAX_OWNERS: usize = 200;

pub(super) fn read(
    store: &Path,
    manifest: ContentDigest,
    query: EndPlateQuery,
) -> Result<(Reply, Vec<u8>), Refusal> {
    if let EndPlateQuery::Selection(ids) = &query {
        if ids.is_empty() || ids.len() > 5 {
            return Err(Refusal::invalid("select one to five bound end plate parts"));
        }
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        if unique.len() != ids.len() {
            return Err(Refusal::invalid("a selected role appears twice"));
        }
    }
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    let stale = || {
        Refusal::new(
            ErrorCode::BaseRevisionMismatch,
            "the displayed model changed; reload the component catalog",
        )
    };
    let revision = store.open()?;
    if revision.info().manifest_digest() != manifest {
        return Err(stale());
    }
    let (records, prims) = crate::record::records_and_prims(&revision)?;
    let mut matches = Vec::new();
    for record in &records {
        let RecordPayload::EndPlate(ep) = record.payload else {
            continue;
        };
        let include = match &query {
            EndPlateQuery::Catalog => true,
            EndPlateQuery::Owner(owner) => record.id == *owner,
            EndPlateQuery::Selection(ids) => ids.iter().all(|id| ep.roles().contains(id)),
        };
        if include {
            if !matches.is_empty() && !matches!(query, EndPlateQuery::Catalog) {
                return Err(Refusal::new(
                    ErrorCode::DependencyConflict,
                    "multiple end plates match; choose an explicit owner",
                ));
            }
            if matches.len() == MAX_OWNERS {
                return Err(Refusal::new(
                    ErrorCode::LimitExceeded,
                    "more than 200 end plates; select a bound part first",
                ));
            }
            matches.push((record.id, record.name.clone(), ep));
        }
    }
    if matches.is_empty() && !matches!(query, EndPlateQuery::Catalog) {
        return Err(Refusal::new(
            ErrorCode::NotFound,
            "no end plate owns the entire selection",
        ));
    }
    let mut rows = Vec::new();
    if !matches.is_empty() {
        let groups: BTreeMap<_, _> = crate::bolt::records_of(&prims)?
            .2
            .into_iter()
            .map(|g| (g.id, g.spec))
            .collect();
        for (owner, name, ep) in matches {
            let has_rib = !matches!(query, EndPlateQuery::Catalog)
                && records.iter().any(|record| {
                    matches!(record.payload, RecordPayload::Rib(rib) if rib.owner == owner)
                });
            let ribs = if has_rib {
                crate::rib::ribs_revision(&revision)?
            } else {
                Vec::new()
            };
            let mut owned = ribs.iter().filter(|rib| rib.owner == owner);
            let rib = match (owned.next(), owned.next()) {
                (Some(r), None) => Some(RibSize {
                    id: r.id,
                    shape: r.shape.token().into(),
                    length_mm: r.length_mm,
                    depth_mm: r.depth_mm,
                }),
                _ => None,
            };
            let spec = groups.get(&ep.group).ok_or_else(|| {
                Refusal::new(ErrorCode::NotFound, "the bound bolt group is missing")
            })?;
            let [gauge_mm] = spec.row_spacings_mm.as_slice() else {
                return Err(Refusal::invalid("an end plate needs exactly one gauge"));
            };
            rows.push(EndPlateView {
                rib,
                owner,
                name,
                column: ep.column,
                beam: ep.beam,
                plate: ep.plate,
                weld: ep.weld,
                group: ep.group,
                spacings_mm: spec.spacings_mm.clone(),
                gauge_mm: *gauge_mm,
            });
        }
    }
    if store.open()?.info().manifest_digest() != revision.info().manifest_digest() {
        return Err(stale());
    }
    Ok((Reply::EndPlates(rows), Vec::new()))
}

/// The two values an end plate owner edit may change, in millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndPlateValues {
    /// Longitudinal distances between neighbouring stations along the row.
    pub spacings_mm: Vec<f64>,
    /// The single transverse distance between the two columns.
    pub gauge_mm: f64,
}

/// One end plate edit addressed to its owner.
#[derive(Debug, Serialize, Deserialize)]
pub struct EndPlateEdit {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Persistent record identity.
    #[serde(with = "crate::view::identity")]
    pub owner: ElementId,
    /// The station intervals and gauge to store.
    pub values: EndPlateValues,
}

/// One hole a plate would own: the plate and its clockwise polygon in the plate's local XY.
#[derive(Debug, Serialize, Deserialize)]
pub struct SolvedHole {
    /// The plate that owns the record.
    #[serde(with = "crate::view::identity")]
    pub part: ElementId,
    /// The round hole polygon, in millimetres.
    pub polygon_mm: Vec<[f64; 2]>,
}

/// What an end plate owner edit would drill, as the engine decided it on one verified revision.
/// Nothing is written; the commit decides again on its own base.
#[derive(Debug, Serialize, Deserialize)]
pub struct EndPlatePreview {
    /// Sequence of the revision the decision read.
    pub sequence: u64,
    /// Stations along the row.
    pub stations: usize,
    /// Columns across the row: two, one gauge apart.
    pub columns: usize,
    /// The expanded longitudinal intervals, in millimetres.
    pub spacings_mm: Vec<f64>,
    /// The resolved shank length, in millimetres.
    pub length_mm: f64,
    /// The holes the connected plates would own.
    pub plate_holes: Vec<SolvedHole>,
    /// How many holes the connected members would own.
    pub member_holes: usize,
}

/// Decides one end plate owner edit on the displayed revision through the isolated worker.
/// Reads only: the answer is what the supported edit would drill, or its typed refusal.
pub fn end_plate_preview_at(
    worker: &Path,
    store: PathBuf,
    manifest: ContentDigest,
    owner: ElementId,
    values: EndPlateValues,
    control: &Control,
) -> Result<EndPlatePreview, Failure> {
    let request = Request::EndPlatePreview {
        store,
        manifest,
        owner,
        values,
    };
    match exchange(worker, request, Some(control))? {
        (Reply::EndPlatePreview(preview), bundle) if bundle.is_empty() => Ok(preview),
        _ => Err(malformed()),
    }
}

/// Applies one end plate owner edit and its regenerated drilling in one revision.
pub fn edit_end_plate_at(
    worker: &Path,
    request: EndPlateEdit,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let owner = request.owner;
    match exchange(
        worker,
        Request::EndPlateEdit(Box::new(request)),
        Some(control),
    )? {
        (Reply::EndPlateChanged(change), bundle) if change.id == owner && bundle.is_empty() => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn solve(
    store: &Path,
    manifest: ContentDigest,
    owner: ElementId,
    values: EndPlateValues,
) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    let stale = || {
        Refusal::new(
            ErrorCode::BaseRevisionMismatch,
            "the displayed model changed; reload the component catalog",
        )
    };
    let revision = store.open()?;
    let sequence = revision.info().sequence();
    if revision.info().manifest_digest() != manifest {
        return Err(stale());
    }
    drop(revision);
    let context = super::element::mutation_context(None)?;
    let solved =
        crate::bolt::solve_end_plate(&store, &context, owner, values.spacings_mm, values.gauge_mm)?;
    if store.open()?.info().manifest_digest() != manifest {
        return Err(stale());
    }
    let plate_holes = solved
        .plate_holes
        .into_iter()
        .map(|hole| SolvedHole {
            part: hole.part,
            polygon_mm: hole.polygon_mm,
        })
        .collect();
    Ok((
        Reply::EndPlatePreview(EndPlatePreview {
            sequence,
            stations: solved.stations,
            columns: solved.columns,
            spacings_mm: solved.spacings_mm,
            length_mm: solved.length_mm,
            plate_holes,
            member_holes: solved.member_holes.len(),
        }),
        Vec::new(),
    ))
}

pub(super) fn commit(request: EndPlateEdit) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let change = crate::bolt::edit_end_plate(
        &store,
        &context,
        request.owner,
        request.values.spacings_mm,
        request.values.gauge_mm,
        &mut NoFault,
    )?;
    Ok((
        Reply::EndPlateChanged(ChangedElement {
            id: request.owner,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}

/// Stored contour of an existing rib, not inferred from a mesh.
#[derive(Debug, Serialize, Deserialize)]
pub struct RibSize {
    /// Rib record, not the plate.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Stored shape token.
    pub shape: String,
    /// First leg.
    pub length_mm: f64,
    /// Second leg.
    pub depth_mm: f64,
}

/// Change only the named legs on the displayed revision.
#[derive(Debug, Serialize, Deserialize)]
pub struct RibEdit {
    /// Project store.
    pub store: PathBuf,
    /// Acting profile.
    pub actor: Option<String>,
    /// Revision displayed in the catalog.
    #[serde(with = "crate::digest_wire")]
    pub manifest: ContentDigest,
    /// End plate record.
    #[serde(with = "crate::view::identity")]
    pub owner: ElementId,
    /// Bound rib record.
    #[serde(with = "crate::view::identity")]
    pub rib: ElementId,
    /// New length if changed.
    pub length_mm: Option<f64>,
    /// New depth if changed.
    pub depth_mm: Option<f64>,
}

/// Run the existing owner command in the isolated worker.
pub fn edit_rib_at(
    worker: &Path,
    request: RibEdit,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let owner = request.owner;
    match exchange(worker, Request::RibEdit(Box::new(request)), Some(control))? {
        (Reply::EndPlateChanged(change), bundle) if change.id == owner && bundle.is_empty() => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn commit_rib(request: RibEdit) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let change = crate::rib::edit_on(
        &store,
        &context,
        &crate::rib::EditRib {
            target_id: request.rib,
            length_mm: request.length_mm,
            depth_mm: request.depth_mm,
            shape: None,
        },
        &mut NoFault,
        Some((request.manifest, request.owner)),
    )?;
    Ok((
        Reply::EndPlateChanged(ChangedElement {
            id: request.owner,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}
