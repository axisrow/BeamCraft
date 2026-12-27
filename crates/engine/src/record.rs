// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Admission for Q03 records and W02 review threads against the head model.

use crate::footprint::Footprint;
use beamcraft_model::command::CommandError;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use beamcraft_model::record::{CreateRecord, MAX_RECORDS, Record};
use std::collections::BTreeSet;

/// Admits one record creation against the head model: the values, the identity and the
/// project cap. The declared scope and connection ids are stored verbatim and are not
/// required to exist: the contract plans for targets that become missing after an edit,
/// and the check reports such a record as `target_unresolved` instead of blocking the
/// declaration.
pub fn create(
    command: &CreateRecord,
    records: &[Record],
    elements: &BTreeSet<ElementId>,
) -> Result<Footprint, CommandError> {
    command.validate_arguments()?;
    let error = |code, field, message| CommandError::new(code, field, message);
    let mut ids = elements.clone();
    for record in records {
        ids.insert(record.id);
    }
    if !ids.insert(command.record.id) {
        return Err(error(
            ErrorCode::DuplicateId,
            "new_id",
            "record identity is already in use",
        ));
    }
    if records.len() >= MAX_RECORDS {
        return Err(error(
            ErrorCode::LimitExceeded,
            "record",
            "project exceeds the recorded-input cap",
        ));
    }
    if matches!(command.record.payload, RecordPayload::Review(_)) {
        reviews(records.iter().chain([&command.record]), None)?;
    }
    Footprint::for_create(command.record.id, None)
}

use crate::query::snapshot::ViewSnapshot;
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::record::{
    RecordPayload,
    review::{Review, Status},
};
use std::collections::BTreeMap;

fn conflict() -> CommandError {
    CommandError::new(
        ErrorCode::DependencyConflict,
        "review",
        "missing, conflicting or invalid review predecessor or status",
    )
}

/// Annotation mesh pin plus rigid pose, since a review point is in world coordinates.
pub fn body_pin(view: &ViewSnapshot, target: &ElementId) -> Option<ContentDigest> {
    let body = view.element(target)?;
    let mut hash = Sha256::new();
    hash.update(body.full.mesh_digest.as_bytes()).ok()?;
    for coordinate in body.placement_mm.into_iter().chain(body.orientation_xyzw) {
        hash.update(&coordinate.to_le_bytes()).ok()?;
    }
    Some(hash.finalize())
}

/// Current state of a thread. History is ordered by predecessor, never by UUID.
#[derive(Debug)]
pub struct Thread {
    /// Root followed by its immutable decisions.
    pub history: Vec<ElementId>,
    /// Current decision.
    pub status: Status,
    /// Whether a note still addresses the pinned body. Absent for blockers.
    pub resolved_target: Option<bool>,
    /// Exact blocked scope, only while open.
    pub blocked_scope: Option<String>,
}

/// Resolve reviews against a single committed snapshot. Reject forks and orphan updates.
pub fn reviews<'a>(
    records: impl IntoIterator<Item = &'a Record>,
    view: Option<&ViewSnapshot>,
) -> Result<BTreeMap<ElementId, Thread>, CommandError> {
    let mut roots = BTreeMap::new();
    let mut next = BTreeMap::new();
    for record in records {
        let RecordPayload::Review(review) = &record.payload else {
            continue;
        };
        review.validate()?;
        match review {
            Review::Decision {
                thread,
                previous,
                status,
                ..
            } => {
                if next
                    .insert((*thread, *previous), (record.id, *status))
                    .is_some()
                {
                    return Err(conflict());
                }
            }
            _ => {
                roots.insert(record.id, review);
            }
        }
    }
    let mut result = BTreeMap::new();
    for (id, root) in roots {
        let mut history = vec![id];
        let mut last = id;
        let mut status = Status::Open;
        let blocker = matches!(root, Review::MissingInput { .. });
        while let Some((event, decision)) = next.remove(&(id, last)) {
            if decision == status
                || (decision != Status::Open && (decision == Status::Resolved) != blocker)
            {
                return Err(conflict());
            }
            history.push(event);
            last = event;
            status = decision;
        }
        let resolved_target = match root {
            Review::Note { target, mesh, .. } => {
                Some(view.and_then(|v| body_pin(v, target)) == Some(*mesh))
            }
            _ => None,
        };
        let blocked_scope = match root {
            Review::MissingInput { scope, .. } if status == Status::Open => Some(scope.clone()),
            _ => None,
        };
        result.insert(
            id,
            Thread {
                history,
                status,
                resolved_target,
                blocked_scope,
            },
        );
    }
    if !next.is_empty() {
        return Err(conflict());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[allow(clippy::unwrap_used)]
    fn review_history_uses_predecessors_and_rejects_forks() {
        let id = |n| ElementId::parse(&format!("0199e7a0-0000-7000-8000-{n:012}")).unwrap();
        let event = |n, r| Record {
            id: id(n),
            name: "Test".into(),
            payload: RecordPayload::Review(r),
        };
        let root = event(
            3,
            Review::MissingInput {
                scope: "roof".into(),
                missing: "pitch".into(),
                source: "A".into(),
                reason: "missing".into(),
            },
        );
        let resolve = event(
            2,
            Review::Decision {
                thread: id(3),
                previous: id(3),
                status: Status::Resolved,
                evidence: "B".into(),
            },
        );
        let reopen = event(
            1,
            Review::Decision {
                thread: id(3),
                previous: id(2),
                status: Status::Open,
                evidence: String::new(),
            },
        );
        let threads = reviews([&reopen, &resolve, &root], None).unwrap();
        let t = threads.get(&root.id).unwrap();
        assert_eq!(t.history, [id(3), id(2), id(1)]);
        assert_eq!(t.blocked_scope.as_deref(), Some("roof"));
        assert!(reviews([&reopen, &root], None).is_err());
        let fork = event(
            4,
            Review::Decision {
                thread: id(3),
                previous: id(3),
                status: Status::Resolved,
                evidence: "C".into(),
            },
        );
        assert!(reviews([&root, &resolve, &fork], None).is_err());
    }
}
