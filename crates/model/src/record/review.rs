// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! W02 project review records. Decisions append to a thread without replacing its source.
use crate::{
    command::{CommandError, label_is_valid},
    digest::ContentDigest,
    error::ErrorCode,
    id::{ElementId, RevisionId},
    limits::COORDINATE_CAP_MM,
};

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
    /// A named scope may refer to a future stage without any element.
    MissingInput {
        /// Exact stage or scope key.
        scope: String,
        /// Document or parameter still needed.
        missing: String,
        /// Where the requirement comes from.
        source: String,
        /// Why this scope cannot proceed.
        reason: String,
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
            } => {
                scope.trim() == scope
                    && [scope, missing, source, reason]
                        .into_iter()
                        .all(|s| valid(s))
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
            } => vec![
                scope.clone(),
                missing.clone(),
                source.clone(),
                reason.clone(),
            ],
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
            ("missing_input", [scope, missing, source, reason]) => Self::MissingInput {
                scope: scope.clone(),
                missing: missing.clone(),
                source: source.clone(),
                reason: reason.clone(),
            },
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
