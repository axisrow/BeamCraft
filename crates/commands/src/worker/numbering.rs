// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, malformed, unknown_outcome};
use crate::numbering::{DEFAULT_PAGE_SIZE, DISPLAYED_MEMBERS, numbering_preview};
use crate::numbering_approval::approve_numbering;
use beamcraft_engine::numbering::{GroupKind, PartKind, Series, Settings, Status};
use beamcraft_engine::numbering_approval::{
    ApproveNumbering, Currency, StoredStatus, compare_group,
};
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::{digest::ContentDigest, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
#[serde(remote = "Series")]
struct SeriesWire {
    prefix: String,
    start: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Settings")]
pub(super) struct SettingsWire {
    #[serde(with = "SeriesWire")]
    plate: Series,
    #[serde(with = "SeriesWire")]
    beam: Series,
    #[serde(with = "SeriesWire")]
    column: Series,
    #[serde(with = "SeriesWire")]
    assembly: Series,
    tolerance_mm: f64,
    compare_name: bool,
    compare_holes: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "PartKind")]
enum PartKindWire {
    Plate,
    Beam,
    Column,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "GroupKind")]
enum KindWire {
    Part(#[serde(with = "PartKindWire")] PartKind),
    Assembly,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Status")]
enum StatusWire {
    New,
    Overlapping,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "StoredStatus")]
enum StoredWire {
    None,
    Same,
    Different,
    Mixed,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Currency")]
enum CurrencyWire {
    NotApproved,
    Current,
    Stale,
}

/// The portion of a proposed group presented in the preview table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberingGroup {
    /// Proposed mark.
    pub position: String,
    /// Kind of element being numbered.
    #[serde(with = "KindWire")]
    pub kind: GroupKind,
    /// Total number of members.
    pub count: usize,
    /// Whether the mark overlaps another position.
    #[serde(with = "StatusWire")]
    pub status: Status,
    /// How the saved marks compare with the proposal.
    #[serde(with = "StoredWire")]
    pub stored: StoredStatus,
    /// Member identities available for highlighting.
    #[serde(with = "crate::view::identity::list")]
    pub members: Vec<ElementId>,
    /// The group description.
    pub description: String,
}

/// The default preview page and the approval state from the same verified revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberingPreview {
    /// Verified digest required to approve this proposal.
    #[serde(with = "crate::digest_wire")]
    pub preview_token: ContentDigest,
    /// Approval state of the revision.
    #[serde(with = "CurrencyWire")]
    pub state: Currency,
    /// Elements with stored marks.
    pub marked: usize,
    /// Elements without stored marks.
    pub unmarked: usize,
    /// Elements whose stored mark differs from the proposal.
    pub differing: usize,
    /// Proposed position groups on this page.
    pub groups: Vec<NumberingGroup>,
}

/// Approves a proposal against the current verified head.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NumberingApproval {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Settings that produced the reviewed preview.
    #[serde(with = "SettingsWire")]
    pub settings: Settings,
    /// Reviewed proposal digest.
    #[serde(with = "crate::digest_wire")]
    pub preview_token: ContentDigest,
}

/// Counts returned by a completed approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalCounts {
    /// Elements carrying marks.
    pub marks: Option<usize>,
    /// Approved position groups.
    pub groups: Option<usize>,
}

/// Reads the numbering preview in the isolated model worker.
pub fn preview_numbering_at(
    worker: &Path,
    store: PathBuf,
    settings: Settings,
    control: &Control,
) -> Result<NumberingPreview, Failure> {
    let request = Request::PreviewNumbering { store, settings };
    match exchange(worker, request, Some(control))? {
        (Reply::NumberingPreview(preview), bundle) if bundle.is_empty() => Ok(preview),
        _ => Err(malformed()),
    }
}

/// Applies numbered marks using the shared verified commit path.
pub fn approve_numbering_at(
    worker: &Path,
    approval: NumberingApproval,
    control: &Control,
) -> Result<ApprovalCounts, Failure> {
    match exchange(worker, Request::ApproveNumbering(approval), Some(control))? {
        (Reply::NumberingApproved(counts), bundle) if bundle.is_empty() => Ok(counts),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn preview(store: &Path, settings: &Settings) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    let view = numbering_preview(&store, settings, None)?;
    let report = NumberingPreview {
        preview_token: view.preview.token,
        state: view.approval.currency,
        marked: view.approval.marked,
        unmarked: view.approval.unmarked,
        differing: view.approval.differing,
        groups: view
            .preview
            .groups
            .iter()
            .take(DEFAULT_PAGE_SIZE)
            .map(|group| NumberingGroup {
                position: group.position.clone(),
                kind: group.kind,
                count: group.members.len(),
                status: group.status,
                stored: compare_group(group, &view.stored),
                members: group
                    .members
                    .iter()
                    .copied()
                    .take(DISPLAYED_MEMBERS)
                    .collect(),
                description: group.description.clone(),
            })
            .collect(),
    };
    Ok((Reply::NumberingPreview(report), Vec::new()))
}

pub(super) fn approve(request: &NumberingApproval) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let approved = approve_numbering(
        &store,
        &context,
        &ApproveNumbering {
            settings: request.settings.clone(),
            preview_token: request.preview_token,
        },
        &mut NoFault,
    )?;
    Ok((
        Reply::NumberingApproved(ApprovalCounts {
            marks: approved.marks,
            groups: approved.groups,
        }),
        Vec::new(),
    ))
}
