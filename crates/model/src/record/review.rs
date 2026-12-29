// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! W02 project review records. Decisions append to a thread without replacing its source.
use crate::{
    command::{CommandError, label_is_valid},
    digest::ContentDigest,
    error::ErrorCode,
    id::{ElementId, RevisionId},
    limits::COORDINATE_CAP_MM,
    record::MAX_SCOPE,
};
use std::collections::BTreeSet;

/// A decision on a review thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Initial or reopened.
    Open,
    /// Note accepted.
    Approved,
    /// Note declined.
    Rejected,
    /// Input supplied, with evidence.
    Resolved,
}
impl Status {
    /// Stable token for storage and queries.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Resolved => "resolved",
        }
    }
    /// Parse a decision.
    pub fn parse(token: &str) -> Option<Self> {
        [Self::Open, Self::Approved, Self::Rejected, Self::Resolved]
            .into_iter()
            .find(|s| s.token() == token)
    }
}

/// A root or an immutable decision. The record name is the note or event title.
#[derive(Clone, Debug, PartialEq)]
pub enum Review {
    /// A snapshot of the selected saved view and the addressed body.
    Note {
        /// Element bim:id.
        target: ElementId,
        /// Verified project head at placement.
        revision: RevisionId,
        /// Annotation-style body pin.
        mesh: ContentDigest,
        /// World point in millimetres.
        point: [f64; 3],
        /// Encoded W01 view, independent of later sidecar edits.
        camera: String,
    },
    /// A blocker names a stage, which may have no element yet, the elements the missing
    /// input affects, or both.
    MissingInput {
        /// Exact stage or scope key; empty when only elements are named.
        scope: String,
        /// Document or parameter still needed.
        missing: String,
        /// Where the requirement comes from.
        source: String,
        /// Why this scope cannot proceed.
        reason: String,
        /// Elements the missing input affects; empty for a stage only. Stored verbatim: an
        /// element may stop existing, and the blocker then names an id that is gone.
        elements: Vec<ElementId>,
    },
    /// An append-only status change.
    Decision {
        /// Stable root id.
        thread: ElementId,
        /// Last observed event, initially the root.
        previous: ElementId,
        /// Requested new state.
        status: Status,
        /// Required on resolution.
        evidence: String,
    },
}
fn invalid() -> CommandError {
    CommandError::new(
        ErrorCode::InvalidArgument,
        "review",
        "invalid review fields or missing resolution evidence",
    )
}
impl Review {
    /// USD record type.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Note { .. } => "review_note",
            Self::MissingInput { .. } => "missing_input",
            Self::Decision { .. } => "review_status",
        }
    }
    /// Check bounds before storage and after decoding.
    pub fn validate(&self) -> Result<(), CommandError> {
        let valid = |s: &str| label_is_valid(s) && !s.trim().is_empty();
        let ok = match self {
            Self::Note { point, camera, .. } => {
                point
                    .iter()
                    .all(|v| v.is_finite() && v.abs() <= COORDINATE_CAP_MM)
                    && !camera.is_empty()
                    && camera.len() <= 16384
            }
            Self::MissingInput {
                scope,
                missing,
                source,
                reason,
                elements,
            } => {
                // A stage or at least one element is named, never neither.
                let named = if scope.is_empty() {
                    !elements.is_empty()
                } else {
                    scope.trim() == scope && valid(scope)
                };
                named
                    && [missing, source, reason].into_iter().all(|s| valid(s))
                    && elements.len() <= MAX_SCOPE
                    && elements.iter().collect::<BTreeSet<_>>().len() == elements.len()
            }
            Self::Decision {
                status, evidence, ..
            } => {
                if *status == Status::Resolved {
                    valid(evidence)
                } else {
                    evidence.is_empty()
                }
            }
        };
        ok.then_some(()).ok_or_else(invalid)
    }
    /// Ordered fields shared by the USD writer and request fingerprint.
    pub fn fields(&self) -> Vec<String> {
        match self {
            Self::Note {
                target,
                revision,
                mesh,
                point: [x, y, z],
                camera,
            } => vec![
                target.to_string(),
                revision.to_string(),
                mesh.to_string(),
                x.to_string(),
                y.to_string(),
                z.to_string(),
                camera.clone(),
            ],
            Self::MissingInput {
                scope,
                missing,
                source,
                reason,
                elements,
            } => {
                let mut fields = vec![
                    scope.clone(),
                    missing.clone(),
                    source.clone(),
                    reason.clone(),
                ];
                fields.extend(elements.iter().map(ToString::to_string));
                fields
            }
            Self::Decision {
                thread,
                previous,
                status,
                evidence,
            } => vec![
                thread.to_string(),
                previous.to_string(),
                status.token().into(),
                evidence.clone(),
            ],
        }
    }
    /// Decode the bounded USD tuple for a known record type.
    pub fn decode(kind: &str, fields: &[String]) -> Option<Self> {
        let id = |s: &str| ElementId::parse(s).ok();
        let value = match (kind, fields) {
            ("review_note", [target, revision, mesh, x, y, z, camera]) => Self::Note {
                target: id(target)?,
                revision: RevisionId::parse(revision).ok()?,
                mesh: mesh.parse().ok()?,
                point: [x.parse().ok()?, y.parse().ok()?, z.parse().ok()?],
                camera: camera.clone(),
            },
            // The elements follow the four fields of the first form, so a blocker stored
            // without them still reads.
            ("missing_input", [scope, missing, source, reason, elements @ ..]) => {
                Self::MissingInput {
                    scope: scope.clone(),
                    missing: missing.clone(),
                    source: source.clone(),
                    reason: reason.clone(),
                    elements: elements.iter().map(|s| id(s)).collect::<Option<Vec<_>>>()?,
                }
            }
            ("review_status", [thread, previous, status, evidence]) => Self::Decision {
                thread: id(thread)?,
                previous: id(previous)?,
                status: Status::parse(status)?,
                evidence: evidence.clone(),
            },
            _ => return None,
        };
        value.validate().ok()?;
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    /// Sets the stage and the elements of a decoded blocker.
    fn link(blocker: &mut Review, scope: &str, elements: &[ElementId]) {
        let Review::MissingInput {
            scope: stage,
            elements: named,
            ..
        } = blocker
        else {
            panic!("a blocker")
        };
        *stage = scope.to_owned();
        named.clear();
        named.extend_from_slice(elements);
    }

    #[test]
    fn a_blocker_round_trips_and_always_names_a_stage_or_elements() {
        // The first stored form: four fields, a stage and no elements.
        let first = [
            "roof".to_owned(),
            "pitch".to_owned(),
            "A".to_owned(),
            "not issued".to_owned(),
        ];
        let stage_only = Review::decode("missing_input", &first).unwrap();
        assert!(stage_only.validate().is_ok());
        assert_eq!(stage_only.fields(), first);
        let element = ElementId::parse("0199e7a0-0000-7000-8000-000000000001").unwrap();
        // Elements follow the four fields, survive the round trip and may stand alone.
        let mut linked = stage_only.clone();
        link(&mut linked, "", &[element]);
        assert!(linked.validate().is_ok());
        assert_eq!(
            Review::decode("missing_input", &linked.fields()),
            Some(linked.clone())
        );
        // Neither a stage nor an element is refused, as is a repeated element.
        link(&mut linked, "", &[]);
        assert!(linked.validate().is_err());
        link(&mut linked, "", &[element, element]);
        assert!(linked.validate().is_err());
        // A blocker may name a stage and elements together.
        link(&mut linked, "roof", &[element]);
        assert_eq!(linked.fields().len(), 5);
        assert_eq!(
            Review::decode("missing_input", &linked.fields()),
            Some(linked.clone())
        );
    }
}
