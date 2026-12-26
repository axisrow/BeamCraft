# Recorded test gate

Owner decision 2026-10-31, replacing the literal `cargo test --workspace` rule in fork
PR #346. Refs [issue #342](https://github.com/axisrow/BeamCraft/issues/342).
This specification becomes operational with the implementation PR, not this docs-only PR.

## Local verification

The platform-independent Rust tool `beamcraft-test-gate` provides:

```sh
cargo run --locked -p beamcraft-test-gate -- check
cargo run --locked -p beamcraft-test-gate -- check --scope full
cargo run --locked -p beamcraft-test-gate -- check --scope cli --ui-independent-reason "..."
```

`check` defaults to automatic scope, also when queued. Select against the entire verified
base-to-head diff including deleted paths and both sides of renames, again under the gate
lock. Print the scope and reason before building. An explicit `full` always runs the workspace;
a forced narrow scope fails if ineligible. A staged sync never narrows.

`full` runs non-mutating format validation, Clippy with warnings denied, all
workspace nextest targets, doctests, and documentation with `RUSTDOCFLAGS="-D warnings"`.
All scopes retain format validation and run every test and doctest of the selected packages.
Never use a test-name filter or the `fast` profile for a gate.

- `cli` covers the CLI and USD worker, without building the UI. Tests and CLI help can
  qualify automatically. Other CLI implementations require an explicit explanation of
  unchanged UI-consumed commands, options and JSON. Forced CLI always needs that assertion.
- `ui` covers UI tests and presentation changes, not command bridges. Build both matching
  companion binaries before running UI acceptance. This does not select their test suites.
- Mixed changes, entry points and protocol boundaries, shared crates, manifests/lockfiles,
  build settings, contracts and uncertain inputs require `full`. Ordinary accompanying
  Markdown is allowed. See the [launcher guide](../../tools/test-gate/README.md).

Use cargo-nextest 0.9.149 with `--no-fail-fast`, followed by mandatory doctests with
`--no-fail-fast`. A failed ordinary test does not suppress doctests when compilation succeeded.
Record every exit status; a later successful command cannot erase an earlier failure.
No automatic retries, successful timeouts, or silent empty/incomplete runs.

Use one OS-level heavy-gate lock per user on the machine, shared across worktrees. Lock wait,
compilation, downloads, archive preparation and extraction are outside test execution budgets.
Doctest execution includes compilation of the examples after dependencies have been prepared.
Do not kill other developers' builds; developers use the common runner for heavy checks.

An eligible report requires the exact clean source snapshot to remain unchanged throughout
the gate. Store logs and a versioned JSON report under ignored build output. Record commit,
tree, base commit, OS, architecture, scope, UI-independence explanation, tool versions, selected
test count, selection reason, stage exit statuses and durations. The report must explicitly
distinguish CLI and UI test coverage from prerequisite builds. Publishing is separate.

## Runtime budgets

| Execution | Maximum |
| --- | --- |
| Individual nextest test | 120 seconds |
| CI test partition | 180 seconds |
| Local CLI nextest run | 300 seconds |
| Local UI or workspace nextest run | 600 seconds |
| Doctest command after dependency preparation | 120 seconds |

Slow tier (#738 P6, owner decision 2026-11-17 on the P1 stopgap): the only exceptions to
the table's budgets are the named overrides in `.config/nextest.toml`, each a 240-second
budget (30 s × 8, the R01 founding budget) for a test that must stay at deliberate scale or
deliberately attaches a large fixture, measures green well below the default cap unloaded,
and is load-sensitive enough on the shared machine that a budget kill would read as a
regression. Membership is an exact-name filter validated at parse time, is reviewed like
code, and needs a measured median plus a note naming what the scale is for; the founding
member is the R01 bounding test with its 9,500-prim source, and the run-script-converted
#738 budget tests are members too. Every other test keeps the table's budgets.

On the shared machine, run the recorded gate in a quiet window: the recorded evidence shows
2-3.5× load inflation while a neighbour's heavy build runs, and every recorded budget
failure to date is a loaded run (#738 R7). Quiet-window discipline applies before
publishing receipts.

A machine that cannot meet these budgets is refused up front instead of dying at the global
budget with most tests never started ([issue #838](https://github.com/axisrow/BeamCraft/issues/838)).
Before the first stage, and again after a queue wait, the runner probes macOS Low Power Mode
(`kern.lowpowermode`, falling back to `pmset -g` when the OID is absent on newer releases) and
fails in seconds with an explicit throttle verdict: "record the gate on normal power".
Overnight and throttled gates are forbidden by default, and the gate now enforces that itself.
An unreadable probe is not evidence of throttling and never refuses; the runner's conformance
fixtures simulate the refusal with `BEAMCRAFT_GATE_TEST_THROTTLED`, which can only add a
refusal.

A recorded gate also refuses to read the user's real application configuration ([issue
#841](https://github.com/axisrow/BeamCraft/issues/841)). Without `BEAMCRAFT_CONFIG_DIR`, test
children resolve settings to the real profile, where sibling workers' local runs leave recent
entries that decide test outcomes. The gate requires the variable; a machine without a real
configuration (CI, a fresh account) is never refused. Workers export `BEAMCRAFT_CONFIG_DIR`
to a fresh empty directory for any local test iteration, and UI tests fail loudly when they
would touch the real config.

Timeouts fail, terminate the affected process tree, and retain available diagnostics. Keep the
per-test and global nextest settings in versioned profiles. Changing budgets requires review;
the runner must not silently relax them on slow hardware or infer a new budget from failures.
Existing build-job watchdogs remain separate from these execution budgets.

Full UI checks fail when their required CLI or GPU adapter is missing, instead of reporting
an early successful `SKIP`. A software Vulkan adapter is sufficient on headless Linux.
Platform-conditional tests remain platform-conditional; other partitions' excluded tests do
not count as missing coverage.

## Shared-machine load

A gate must not take the owner's session hostage while it runs ([issue
#781](https://github.com/axisrow/BeamCraft/issues/781), owner order 2026-11-23). Two runner
settings, neither of which changes what a gate verifies or moves a budget:

- The runner starts its children below interactive work, and their own children inherit it:
  clamped to utility QoS on macOS, niced on other Unix systems, in the below-normal priority
  class on Windows. Priority is not a test input and is not recorded. It keeps the owner's
  session responsive; it does not make a gate faster than a neighbour's build, because a gate
  then yields to any normal-priority work, so the quiet-window discipline still applies to it.
- `BEAMCRAFT_GATE_MAX_JOBS` caps Cargo build jobs and nextest test threads. It is environment
  provenance, not policy: unset or empty keeps the tools' defaults and leaves the report
  unchanged; a set value must be a positive integer, is recorded as `max_jobs`, and a capped
  run must still meet the budgets in the table above. Choosing a ceiling is described in
  `tools/test-gate/README.md`.

One gate at a time, in queue order ([issue #827](https://github.com/axisrow/BeamCraft/issues/827),
owner order 2026-12-12). On a shared machine a worker asks the runner for the gate queue and is
answered with its place, an estimate and the current holder's liveness, so the runner waits for
the worker instead of every worker probing the load. The supervisor can stop only its own
unresponsive child; peers discard unlocked, abandoned requests without signalling a PID.
The oldest ready check wins. A check waiting for load keeps its place but no system lock or
exclusive turn. One waiter probes; eligible work can pass it. Admission rechecks ownership
and readiness under the system lock; timing excludes pre-start waits from occupancy.
Participation is explicit (`check --wait`)
or automatic for AO workers in a clone opted in with `beamcraft.gateQueue=true`.
By default a check ignores even an active queue and still takes the system lock.
The discipline is in `tools/test-gate/README.md`.

Memory is a dimension of admission ([issue #870](https://github.com/axisrow/BeamCraft/issues/870),
owner order 2026-12-21, recalibrated the same day by
[#876](https://github.com/axisrow/BeamCraft/issues/876)). Load is what a waiter sees, but every
recorded budget death on the shared machine ran with the compressor holding 6–11 GB, and none of
them was distinguishable from an idle machine by the other readings. The quiet window therefore
holds a gate while the compressor is over its 10 GiB ceiling, read from `vm_stat`, or swap in
use is over its 13.5 GiB ceiling, next to the two load averages, with the same three spaced
probes and without losing its place; the log and `queue --list` name memory pressure and the
ceiling the reading crossed. A gate that fails with only budget-killed tests while either peak
crossed its ceiling is recorded as a `memory-pressure` outcome, never as a failing change. A run
with any real failure stays a failed gate, whatever the machine was doing. The ceilings live in
one setting, `BEAMCRAFT_GATE_ADMISSION`. Neither memory reading alone separates a death from an
idle day, which is why there are two: on the idle shared Mac swap sits at 11–13 GiB and the
compressor at 8–9 GiB, and the recorded deaths overlap those bands, so each ceiling stops only
readings no idle machine reaches and both are calibrated per machine (the owner's calibration of
2026-12-22 set the compressor default at 10 GiB after a measured idle band of 7.83–9.09 GiB);
the free-memory percentage reported 35% free while the machine was killing runs. A gate outside
the queue, the no-PR sync gate included,
opts into the same ceilings with `check --guard`, which refuses before any stage. No budget
moves, and the runner does not stretch one for a pressed machine. The thresholds, the probe and
the failure modes of the readings are specified in `tools/test-gate/README.md`.

Load is the last admission dimension still calibrated for a machine we do not have
([issue #882](https://github.com/axisrow/BeamCraft/issues/882)). The original band of
`load1 < 4`, `load5 < 5` assumed a dedicated build box: the owner's interactive desktop holds
load 7–16 during the workday, so the calm window never opened on a working day and gate
tickets stacked for hours while master kept moving. The default band is now `load1 < 8`,
`load5 < 10` — where a working desktop idles — and it is safe there because the heavy phase
runs below interactive priority (utility QoS on macOS, the first runner setting above): an
admitted gate shares the CPU with foreground apps instead of starving them, which is what the
ceiling protects in the first place. What the ceiling does not protect is the gate's own
execution budgets; those the priority clamp and the budgets themselves guard, and a gate that
runs slower under load warns against its norm. The three spaced probes, the refusal verdicts
and the per-machine override through `BEAMCRAFT_GATE_ADMISSION` are unchanged. An operator on
a quiet machine — a dedicated build box, a night schedule — tightens the band back down in
that one setting.

Measurement came first, and it moved the blame. The freezes were a leaked system daemon: on
the shared Mac `fseventsd` held 47 GB with 55 of 56 GB of swap in use, and the machine was
paging at idle. After its restart the same cold gate took 319 s instead of 574-605 s, its tests
stage 225 s instead of 353-378 s, and one cold gate (1.87 million disk writes) left the
daemon's footprint unchanged. The settings above are the gate's own contribution to a
responsive machine; a machine-level leak is fixed by restarting the daemon, not in the
repository. Before blaming a gate, read memory by footprint (`top -o mem`), not resident size.

## CI selection and report transport

After a successful committed-source check, an explicit publish command places the report in
a delimited machine block in the PR description, preserving the human description. PR edits,
new commits and base updates invalidate old CI selection. The tested head and base must match
the current PR; require the branch to include that base so the local source is the merge tree.
Validate report structure, successful required stages, inventory and scope before selecting OSes.

A `pull_request` event carries a description snapshot that predates the publication landing
seconds after the triggering push. Planning reads the snapshot as the fast path and, when it holds
no receipt current for the run's exact head and base, polls the live PR description for at most
two minutes before failing; a window without a current receipt still fails, and every attempt
keeps the head, base and tree binding. Master pushes and manual dispatches read the live
description directly, so they have no such startup race; a dispatch without its source `--ref`
branch runs the default branch's workflow there and can only plan through the `pr_number` input.
Publication itself fires nothing: `ci.yml` does not trigger on the `edited` event, so no
second run follows a receipt publish and no run ends cancelled because of a publish. The
still-waiting first run picks the receipt up through its own grace-window poll and goes green
itself; a receipt published later than that window is picked up by rerunning the failed jobs of
the PR's own run, because a later attempt skips the snapshot and reads only the live description
inside its own grace window, while a dispatched run, though it validates the receipt, is not
attached to the PR and never turns its checks green.

| Local report OS | CI quality lanes (ci.yml) | Selected tests (platform track) |
| --- | --- | --- |
| Linux | macOS, Windows | Linux, macOS, Windows |
| macOS | Linux, Windows | Linux, macOS, Windows |
| Windows | Linux, macOS | Linux, macOS, Windows |

Owner decision 2026-11-05 (CI wall time, issue [Apibim-com#239](https://github.com/Apibim-com/BeamCraft/issues/239)):
the CI wall no longer waits for cross-platform test execution; two workflows split the duty.
`ci.yml` is the required aggregate of every pull request, push and dispatch: `ci-plan` still
validates a current local receipt exactly as before and selects the two operating systems other
than the recorded local one for the compile-and-lint quality lanes (format, Clippy, fixtures,
boundaries, docs on the primary lane), plus WASM, licences and the cold release gate; a single
`CI verdict` remains the required check.

For [#840](https://github.com/axisrow/BeamCraft/issues/840), the same verified scope selects
Clippy and docs packages and, on integration pushes, `ci-platform.yml` test archives and
doctests. Narrow evidence must cover the whole push from its previous tip. A planning
failure stays red and falls back to full platform tests. UI archives include the matching CLI
and worker binaries. The nightly and manual platform runs always cover the entire workspace.
The platform track remains outside the PR wall on all three OSes, with the same fixed budgets
and evidence uploads. Never advertise a narrow receipt as full coverage. Use a full platform
run before release. Every partition of a platform's canonical shard count must
run: dropping a partition for runner-capacity convenience is a coverage regression, not a
scheduling choice.

Format, documentation, WASM, licence and boundary checks must not disappear from `ci.yml`.
A single `CI verdict` fails if planning or any required check fails or is unexpectedly skipped.
Missing/invalid/stale reports fail planning; never fall back to silently skipping another OS or
accepting an old green result.

On master pushes, locate the merged PR and require its tested tree to equal the actual commit
tree, supporting merge, squash and rebase integration. Manual runs need the same applicable
report. Direct pushes without one fail. The one sanctioned direct push is an upstream-sync
merge (owner decision 2026-11-04: it lands on the fork's `master` without a pull request): a
full local gate may check the staged merge tree — require no unstaged/untracked source changes,
verify the tree again after the gate, and bind the report into the merge commit message. Accept
it only when the created commit has that tree and the expected merge ancestry. No PR is
auto-merged.

Release builds/installers retain their existing full platform coverage. Open PRs need fresh
reports when the implementation is enabled.

## Acceptance

Exercise CLI-only selection without UI artifacts, rejection of shared changes, ordinary-test
and doctest failures, individual/global timeout process cleanup on all three OSes, empty or
missing reports, stale head/base/tree rejection, all three two-OS selections, PR merge-tree
matching, sync report binding, cross-worktree locking, missing UI prerequisites, and the
verdict that accepts the platform-track hand-off. Use real small subprocess fixtures for
failure/timeout cases, not only command-string assertions.
