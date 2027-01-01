# Local gate build lifecycle

The default local gate still uses its existing child target. An unmarked gate,
release, CI archive/partition or staged sync has no cleanup authority. Do not
tag a build that supplies a package for manual QA as disposable.

With an ordinary local `check`, choose its purpose explicitly:

```sh
BEAMCRAFT_GATE_BUILD_PURPOSE=test/disposable cargo run --locked -p beamcraft-test-gate -- check --scope full
BEAMCRAFT_GATE_BUILD_PURPOSE=qa/retain cargo run --locked -p beamcraft-test-gate -- check --scope full
```

A marked gate requires unset `CARGO_TARGET_DIR` and `CARGO_BUILD_BUILD_DIR` and creates a fresh, exclusive
child under `target/test-gate/build-runs/`. It never adopts a pre-existing
target, including one left by a crashed process. Cargo metadata must identify both
the target and intermediate build directory as that exact child before the
build and before cleanup; external split-cache configuration is refused. The wrapper and gate reports
are outside this child's Cargo target.

After all ordinary stages finish, the gate writes the normal test report. For
a disposable run with a successful report or complete ordinary assertion
failure diagnostics (no killed or incomplete tests), it syncs the evidence, verifies
the run ownership marker, Cargo cache tag, observed device/inode, canonical path, Git index and Cargo metadata, checks
for open files, runs Cargo's dry-run clean, and rechecks before cleaning the
exact path. Each entry's identity and change times must still match, not only total bytes. The existing cross-worktree lease remains held throughout.
See [Cargo metadata](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html)
and [Cargo clean](https://doc.rust-lang.org/cargo/commands/cargo-clean.html).
No new dependency or scheduler is introduced.

The `build-lifecycle.json` in the report directory identifies the purpose and
owned target. `cleanup-result.json` records the cleanup disposition and logical
file bytes before and after (not a claim about physical free space or hard-link
deduplication). Cargo's cleanup logs and handle probes stay alongside the test
evidence. Cleanup failure never changes the test verdict. An interruption can
leave `cleanup-started.json` without a result: do not infer cleanup succeeded.
Each new gate owns a different target and never retries this incomplete cleanup.

An incomplete or uncertain failed report, unavailable or uncertain handle probe, unexpected
artifact (including nested outputs and unverifiable nonempty build-script output directories), linked/special file, changed ownership, foreign or tracked
path keeps the target. An ordinary marked build needs `lsof` on Unix to verify
that there are no open handles; missing probe or non-Unix platform is a hold,
not a successful cleanup. A QA-retained target deliberately remains after the
report and must stay until an explicit QA decision and independently verified
release. This first slice does not implement a release operation for retained
QA applications or abandoned runs. In particular, do not clean a retained
application merely because a test report passed.

This policy applies only to child outputs created by the marked local recorded
gate. It does not reclaim arbitrary worktree targets, external Cargo caches,
source files or worktrees, and it does not change any coverage or test budget.
