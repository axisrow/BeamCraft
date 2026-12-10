// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, MAX_REQUEST, Reply, Request, exchange, malformed, request_limit};
use crate::filters::{self, MAX_RULE_BYTES};
use beamcraft_engine::limits::MAX_ELEMENTS;
use beamcraft_host::control::Control;
use beamcraft_model::{ErrorCode, digest::ContentDigest, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::Path;

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Match(#[serde(with = "crate::view::identity")] ElementId);

/// Evaluates one persisted rule against the verified model head, optionally requiring its digest.
pub fn matching_elements_at(
    executable: &Path,
    store: &str,
    rule: String,
    manifest: Option<ContentDigest>,
    control: &Control,
) -> Result<Vec<ElementId>, Failure> {
    if store.len() > MAX_REQUEST || rule.len() > MAX_RULE_BYTES {
        return Err(request_limit());
    }
    let request = Request::MatchFilter {
        store: store.to_owned(),
        rule,
        manifest: manifest.map(|digest| digest.to_string()),
    };
    match exchange(executable, request, Some(control))? {
        (Reply::FilterMatches(matches), bundle)
            if bundle.is_empty() && matches.len() <= MAX_ELEMENTS =>
        {
            Ok(matches.into_iter().map(|item| item.0).collect())
        }
        _ => Err(malformed()),
    }
}

pub(super) fn matches(
    store: &str,
    rule: &str,
    manifest: Option<&str>,
) -> Result<(Reply, Vec<u8>), Refusal> {
    if store.len() > MAX_REQUEST || rule.len() > MAX_RULE_BYTES {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "the filter request exceeds its size limit",
        ));
    }
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    let model = filters::read(&store)?;
    if let Some(manifest) = manifest
        && model.manifest.map(|digest| digest.to_string()).as_deref() != Some(manifest)
    {
        return Err(Refusal::new(
            ErrorCode::StaleWorkspace,
            "filter model pin differs",
        ));
    }
    let json = beamcraft_json::decode(rule.as_bytes(), &beamcraft_json::Limits::DEFAULT)
        .map_err(|_| Refusal::invalid("filter rule is invalid JSON"))?;
    let rule = filters::decode_rule(&json, &model.schema)?;
    let matches = filters::query(&model, &rule)?;
    if matches.len() > MAX_ELEMENTS {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "more than 65 536 elements match one rule",
        ));
    }
    Ok((
        Reply::FilterMatches(matches.into_iter().map(Match).collect()),
        Vec::new(),
    ))
}
