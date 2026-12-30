// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, malformed};
use beamcraft_host::control::Control;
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
    for record in records {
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
            matches.push((record.id, record.name, ep));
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
            let spec = groups.get(&ep.group).ok_or_else(|| {
                Refusal::new(ErrorCode::NotFound, "the bound bolt group is missing")
            })?;
            let [gauge_mm] = spec.row_spacings_mm.as_slice() else {
                return Err(Refusal::invalid("an end plate needs exactly one gauge"));
            };
            rows.push(EndPlateView {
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
