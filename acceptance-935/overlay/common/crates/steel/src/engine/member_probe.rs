// SPDX-License-Identifier: MPL-2.0
// Acceptance overlay of issue 935 (fork axisrow/BeamCraft): a scratch build on a scratch
// branch, never merged. It records and never decides.

//! Records every member evaluation of the process for the instrumented CLI (issue 935).

use super::member::MemberBody;
use beamcraft_kernel::acceptance::{ANALYSES, CERT_EXACT, CERT_MAX, OPS_EXACT};
use beamcraft_model::command::CommandError;
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

/// One finished member evaluation.
struct Row {
    holes: usize,
    ok: bool,
    code: String,
    field: &'static str,
    ns: u128,
    analyses: u64,
    cert_exact: u64,
    cert_max: u64,
    ops_exact: u64,
    triangles: usize,
}

static ROWS: Mutex<Vec<Row>> = Mutex::new(Vec::new());

/// A started probe: call [`Probe::finish`] when the evaluation returned.
pub struct Probe {
    holes: usize,
    started: Instant,
    analyses: u64,
    cert_exact: u64,
    ops_exact: u64,
}

/// Starts the probe of one member evaluation of `holes` hole records.
pub fn start(holes: usize) -> Probe {
    Probe {
        holes,
        started: Instant::now(),
        analyses: ANALYSES.load(Relaxed),
        cert_exact: CERT_EXACT.load(Relaxed),
        ops_exact: OPS_EXACT.load(Relaxed),
    }
}

impl Probe {
    /// Records the outcome and the counters this evaluation consumed.
    pub fn finish(self, result: &Result<MemberBody, CommandError>) {
        let (ok, code, field, triangles) = match result {
            Ok(body) => (true, String::new(), "", body.solid.triangles().len()),
            Err(error) => (false, error.code.to_string(), error.field, 0),
        };
        let row = Row {
            holes: self.holes,
            ok,
            code,
            field,
            ns: self.started.elapsed().as_nanos(),
            analyses: ANALYSES.load(Relaxed) - self.analyses,
            cert_exact: CERT_EXACT.load(Relaxed) - self.cert_exact,
            cert_max: CERT_MAX.load(Relaxed),
            ops_exact: OPS_EXACT.load(Relaxed) - self.ops_exact,
            triangles,
        };
        if let Ok(mut rows) = ROWS.lock() {
            rows.push(row);
        }
    }
}

/// The recorded evaluations, one line each.
pub fn lines() -> Vec<String> {
    let Ok(rows) = ROWS.lock() else {
        return Vec::new();
    };
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            format!(
                "eval={} holes={} ok={} code={} field={} ns={} analyses={} cert_exact={} \
                 cert_max={} ops_exact={} triangles={}",
                index + 1,
                row.holes,
                u8::from(row.ok),
                row.code,
                row.field,
                row.ns,
                row.analyses,
                row.cert_exact,
                row.cert_max,
                row.ops_exact,
                row.triangles,
            )
        })
        .collect()
}

/// The process totals.
pub fn totals() -> String {
    let evals = ROWS.lock().map_or(0, |rows| rows.len());
    format!(
        "evals={} analyses={} cert_exact={} cert_max={} ops_exact={}",
        evals,
        ANALYSES.load(Relaxed),
        CERT_EXACT.load(Relaxed),
        CERT_MAX.load(Relaxed),
        OPS_EXACT.load(Relaxed),
    )
}
