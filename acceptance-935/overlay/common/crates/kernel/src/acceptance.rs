// SPDX-License-Identifier: MPL-2.0
// Acceptance overlay of issue 935 (fork axisrow/BeamCraft): a scratch build on a scratch
// branch, never merged. The counters are relaxed, process-wide and read by no decision.

//! Process-wide counters of one instrumented build (acceptance harness of issue 935).

use std::sync::atomic::{AtomicU64, Ordering};

/// G06 predicate sets constructed: one per certification analysis.
pub static ANALYSES: AtomicU64 = AtomicU64::new(0);
/// Exact-integer fallbacks charged by the G06 certifications.
pub static CERT_EXACT: AtomicU64 = AtomicU64::new(0);
/// Largest number of fallbacks charged by one G06 predicate set.
pub static CERT_MAX: AtomicU64 = AtomicU64::new(0);
/// Exact-integer fallbacks charged by the operation budgets (plane side tests).
pub static OPS_EXACT: AtomicU64 = AtomicU64::new(0);

/// A certification analysis started.
pub fn analysis() {
    ANALYSES.fetch_add(1, Ordering::Relaxed);
}

/// A certification predicate set charged its `n`-th fallback.
pub fn certified(n: u64) {
    CERT_EXACT.fetch_add(1, Ordering::Relaxed);
    CERT_MAX.fetch_max(n, Ordering::Relaxed);
}

/// An operation budget charged one fallback.
pub fn operation() {
    OPS_EXACT.fetch_add(1, Ordering::Relaxed);
}
