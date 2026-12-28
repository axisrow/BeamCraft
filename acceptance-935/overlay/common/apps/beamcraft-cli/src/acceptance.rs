// SPDX-License-Identifier: MPL-2.0
// Acceptance overlay of issue 935 (fork axisrow/BeamCraft): a scratch build on a scratch
// branch, never merged.

//! The acceptance report of issue 935: with `BEAMCRAFT_ACCEPTANCE` set, the member evaluations
//! and the kernel counters of this process go to stderr after the reply.

/// Prints the report to stderr when `BEAMCRAFT_ACCEPTANCE` is set; prints nothing otherwise.
pub fn report() {
    if std::env::var_os("BEAMCRAFT_ACCEPTANCE").is_none() {
        return;
    }
    for line in steel::acceptance::lines() {
        eprintln!("BC935 {line}");
    }
    eprintln!("BC935 total {}", steel::acceptance::totals());
    eprintln!("BC935 peak_rss_kib {}", peak_rss_kib());
}

/// `VmHWM` of this process in KiB, or `0` where `/proc` is absent.
fn peak_rss_kib() -> u64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    status
        .lines()
        .find_map(|line| {
            let value = line.strip_prefix("VmHWM:")?;
            value
                .trim()
                .strip_suffix("kB")
                .and_then(|kib| kib.trim().parse().ok())
        })
        .unwrap_or(0)
}
