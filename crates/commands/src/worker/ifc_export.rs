// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, unknown_outcome};
use crate::export::{ExportRequest, Status};
use beamcraft_host::control::Control;
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

/// Exports the accepted model to an IFC4 STEP file.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfcExport {
    /// Store holding the accepted revision.
    pub store: PathBuf,
    /// Output file named by the user.
    pub output: PathBuf,
    /// Whether to replace a destination that already exists.
    pub overwrite: bool,
}

/// The installed file and its export report summary.
#[derive(Debug, Serialize, Deserialize)]
pub struct ExportedIfc {
    /// Whether the completed export reported any losses.
    pub status: Status,
    /// Total active model elements.
    pub elements_total: usize,
    /// Model elements in the exported file.
    pub exported: usize,
    /// Total export findings.
    pub total_findings: usize,
    /// Installed IFC file length in bytes.
    pub bytes: u64,
    /// Installed file's SHA-256.
    pub sha256: String,
}

/// Runs the standard IFC export in an isolated model worker.
pub fn export_ifc_at(
    executable: &Path,
    request: IfcExport,
    control: &Control,
) -> Result<ExportedIfc, Failure> {
    match exchange(executable, Request::ExportIfc(request), Some(control))? {
        (Reply::ExportedIfc(report), bundle) if bundle.is_empty() => Ok(report),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn export(request: &IfcExport) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let options = ExportRequest {
        overwrite: request.overwrite,
        ..ExportRequest::default()
    };
    let report = crate::export::export_ifc(&store, &options, &request.output)?;
    let output = report.output.ok_or_else(|| {
        Refusal::new(
            beamcraft_model::ErrorCode::OutcomeUnknown,
            "the exporter did not report the installed file",
        )
    })?;
    Ok((
        Reply::ExportedIfc(ExportedIfc {
            status: report.status,
            elements_total: report.counts.elements_total,
            exported: report.counts.exported,
            total_findings: report.total_findings,
            bytes: output.bytes,
            sha256: output.sha256.to_string(),
        }),
        Vec::new(),
    ))
}
