// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! W02 review operations for the native inspector. Only the worker opens the store.
use super::{Failure, Reply, Request, exchange, malformed, unknown_outcome};
use crate::record::{camera_json, create_record, note, review_report};
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::{
    ErrorCode,
    id::ElementId,
    record::{
        CreateRecord, Record, RecordPayload,
        review::{Review, Status},
    },
};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::{collections::BTreeMap, path::Path};

/// A single update committed through the project's record pipeline.
#[derive(Debug, Serialize, Deserialize)]
pub enum Edit {
    /// A face hit and W01 camera captured together in the displayed revision.
    Note {
        /// The note's text.
        text: String,
        /// Picked bim:id.
        target: String,
        /// World coordinates in mm.
        point: [f64; 3],
        /// Encoded W01 view.
        camera: String,
        /// Displayed revision digest.
        base: String,
    },
    /// A missing input does not require a model element: it names a stage, elements or both.
    Block {
        /// Exact stage name; empty when only elements are named.
        scope: String,
        /// Missing document or parameter.
        missing: String,
        /// Source of the requirement.
        source: String,
        /// Why the scope cannot proceed.
        reason: String,
        /// Affected element bim:ids.
        elements: Vec<String>,
    },
    /// Append a decision only to the tip the operator saw.
    Decide {
        /// Stable record id.
        thread: String,
        /// Observed event id.
        previous: String,
        /// Requested status token.
        status: String,
        /// Evidence for a resolved blocker.
        evidence: String,
    },
}

/// A review root with its current state and decision history.
#[derive(Debug, Serialize, Deserialize)]
pub struct Row {
    /// Stable root.
    pub id: String,
    /// Expected predecessor for the next decision.
    pub previous: String,
    /// Authored title.
    pub name: String,
    /// Current status.
    pub status: String,
    /// Exact blocked scope, absent for closed blockers and notes.
    pub blocked_scope: Option<String>,
    /// Elements an open blocker names; empty for closed blockers and notes.
    pub blocked_elements: Vec<String>,
    /// Ordered decisions and any resolution evidence.
    pub history: Vec<(String, String)>,
    /// Root fields.
    pub details: Details,
}

/// Disjoint note and blocker displays.
#[derive(Debug, Serialize, Deserialize)]
pub enum Details {
    /// Placement and current binding.
    Note {
        /// Original target.
        target: String,
        /// Placement revision.
        revision: String,
        /// Original world coordinates.
        point: [f64; 3],
        /// Camera name.
        camera: String,
        /// Whether the body still matches.
        resolved: bool,
        /// Why the target is unresolved, `changed` or `deleted`; absent while it matches.
        reason: Option<String>,
    },
    /// Missing input details. The row name is the missing input.
    Block {
        /// Scope even after resolution.
        scope: String,
        /// Requirement source.
        source: String,
        /// Explanation.
        reason: String,
        /// Missing input.
        missing: String,
        /// Affected elements, even after resolution.
        elements: Vec<String>,
    },
}

/// Read current threads through the same query as record-list.
pub fn list_at(executable: &Path, store: &Path, control: &Control) -> Result<Vec<Row>, Failure> {
    match exchange(
        executable,
        Request::Reviews(store.to_owned()),
        Some(control),
    )? {
        (Reply::Reviews(rows), bundle) if bundle.is_empty() => Ok(rows),
        _ => Err(malformed()),
    }
}

/// Submit one edit to the isolated worker.
pub fn edit_at(
    executable: &Path,
    store: &Path,
    edit: Edit,
    control: &Control,
) -> Result<(), Failure> {
    match exchange(
        executable,
        Request::EditReview(store.to_owned(), Box::new(edit)),
        Some(control),
    )? {
        (Reply::ReviewSaved, bundle) if bundle.is_empty() => Ok(()),
        _ => Err(unknown_outcome()),
    }
}

fn invalid() -> Refusal {
    Refusal::new(
        ErrorCode::InvalidArgument,
        "invalid review request or history",
    )
}

pub(super) fn list(path: &Path) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(path.to_str().ok_or_else(invalid)?)?;
    let report = review_report(&store)?;
    let records: BTreeMap<_, _> = report.records.iter().map(|r| (r.id, r)).collect();
    let mut rows = Vec::new();
    for (id, t) in report.threads {
        let root = records.get(&id).ok_or_else(invalid)?;
        let details = match &root.payload {
            RecordPayload::Review(Review::Note {
                target,
                revision,
                point,
                camera,
                ..
            }) => {
                let view = beamcraft_host::views::view_from_json(&camera_json(camera)?)?;
                Details::Note {
                    target: target.to_string(),
                    revision: revision.to_string(),
                    point: *point,
                    camera: view.name,
                    resolved: t
                        .target
                        .is_some_and(beamcraft_engine::record::Target::resolved),
                    reason: t
                        .target
                        .filter(|target| !target.resolved())
                        .map(|target| target.token().to_owned()),
                }
            }
            RecordPayload::Review(Review::MissingInput {
                scope,
                missing,
                source,
                reason,
                elements,
            }) => Details::Block {
                scope: scope.clone(),
                missing: missing.clone(),
                source: source.clone(),
                reason: reason.clone(),
                elements: elements.iter().map(ToString::to_string).collect(),
            },
            _ => return Err(invalid()),
        };
        let mut history = Vec::new();
        for event in t.history.iter().skip(1) {
            let RecordPayload::Review(Review::Decision {
                status, evidence, ..
            }) = &records.get(event).ok_or_else(invalid)?.payload
            else {
                return Err(invalid());
            };
            history.push((status.token().to_owned(), evidence.clone()));
        }
        rows.push(Row {
            id: id.to_string(),
            previous: t.history.last().ok_or_else(invalid)?.to_string(),
            name: root.name.clone(),
            status: t.status.token().to_owned(),
            blocked_scope: t.blocked_scope,
            blocked_elements: t.blocked_elements.iter().map(ToString::to_string).collect(),
            history,
            details,
        });
    }
    Ok((Reply::Reviews(rows), Vec::new()))
}

pub(super) fn save(path: &Path, edit: Edit) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(path.to_str().ok_or_else(invalid)?)?;
    let context = super::element::mutation_context(None)?;
    let id = ElementId::from_uuid(crate::project::creation::fresh_id()?);
    let parse = |s: &str| ElementId::parse(s).map_err(|_| invalid());
    let (name, value) = match edit {
        Edit::Note {
            text,
            target,
            point,
            camera,
            base,
        } => {
            let view = beamcraft_host::views::view_from_json(&camera_json(&camera)?)?;
            let value = note(&store, id, parse(&target)?, point, &view)?;
            // create_record rechecks the pinned revision against its transaction base.
            let head = session::pipeline::summarize(store.open()?.info());
            if head.manifest_digest.to_string() != base
                || !matches!(&value,Review::Note{revision,..} if revision.to_string()==head.revision_id)
            {
                return Err(Refusal::new(
                    ErrorCode::DependencyConflict,
                    "model changed; refresh and pick the face again",
                ));
            }
            (text, value)
        }
        Edit::Block {
            scope,
            missing,
            source,
            reason,
            elements,
        } => (
            missing.clone(),
            Review::MissingInput {
                scope,
                missing,
                source,
                reason,
                elements: elements
                    .iter()
                    .map(|s| parse(s))
                    .collect::<Result<_, _>>()?,
            },
        ),
        Edit::Decide {
            thread,
            previous,
            status,
            evidence,
        } => {
            let decision = Status::parse(&status).ok_or_else(invalid)?;
            (
                status,
                Review::Decision {
                    thread: parse(&thread)?,
                    previous: parse(&previous)?,
                    status: decision,
                    evidence,
                },
            )
        }
    };
    let command = CreateRecord {
        record: Record {
            id,
            name,
            payload: RecordPayload::Review(value),
        },
    };
    create_record(&store, &context, &command, &mut NoFault)?;
    Ok((Reply::ReviewSaved, Vec::new()))
}
