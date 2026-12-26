# Optional MacBook fallback for axisrow/BeamCraft

Run these commands from a trusted checkout. Installation is per user and opt-in.
It installs a copy of the gate and a LaunchAgent. It does not register a GitHub runner.
The Mac must have Git, authenticated GitHub CLI read access to the fork's Actions reports,
Rust 1.99.1 with Clippy and rustfmt, stable with Clippy, and cargo-nextest 0.9.149.
The agent looks in `~/.cargo/bin`, Homebrew's standard bin directories and the system PATH.

```sh
# Inspect the current master and platform attempt without building the checkout.
cargo run --locked -p beamcraft-test-gate -- mac-recheck --dry-run
# Enable nightly checks on the Mac.
cargo run --locked -p beamcraft-test-gate -- mac-recheck install
cargo run --locked -p beamcraft-test-gate -- mac-recheck status
# Optional immediate check outside the scheduling window.
cargo run --locked -p beamcraft-test-gate -- mac-recheck
# Stop and remove the installed copy. Run before installing an updated copy.
cargo run --locked -p beamcraft-test-gate -- mac-recheck uninstall
```

While logged in, the agent checks every 15 minutes from 01:00 through 05:45 local time.
It requires AC power and 15 minutes without input. It never schedules a wake-up.
A late wake outside the window skips the job. Activity, loss of power or reaching 06:00
stops an active run. At most one automatic test attempt starts per local night, including
an interrupted attempt. Manual runs bypass these scheduling limits.

Only the current fork master is eligible. A successful Mac job with all six reports
needs no work, including when another OS failed. A pending workflow gets until the last
slot. For ordinary failures, all six partitions must match the SHA, run, attempt and
inventory. The agent rebuilds from source and repeats the exact binary/test pairs once.
Missing, expired or inconsistent evidence, runner cancellation, build and quality failures
select the full local gate plus the Mac quality checks. No previous commits are queued.

The agent runs integrated code under your account in a disposable checkout. Enable it
only if you trust the fork's master. Downloaded evidence is data only. The agent writes
the selection, source run, test evidence and result under
`~/Library/Application Support/BeamCraft/MacRecheck`. The nightly log is local.
No status, issue, email, PR comment or receipt is published. A local pass leaves the
original GitHub failure intact. GitHub may still send its own workflow notifications.
