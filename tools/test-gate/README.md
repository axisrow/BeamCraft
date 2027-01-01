# BeamCraft recorded test gate

Development-only Rust tool, MPL-2.0, never shipped with the applications. This
runner replaces the literal-Cargo rule.
Requires Rust 1.96+, Git and cargo-nextest **0.9.149**; report publication/CI discovery also
requires an authenticated `gh` CLI. No Python or native GUI dependency is used by this tool.

This file is the guide to the gate itself: how it is run, how its report is published, what it
budgets and how it behaves on a shared machine. A topic that belongs to one module of the fork
is a file of its own beside it, and a pull request that changes that module writes that file:

- [Gate queue](queue.md): `check --wait` and the `queue` commands of `src/queue.rs`.
- [Memory pressure](admission.md): the admission probe and its ceilings, `BEAMCRAFT_GATE_ADMISSION`.
- [MacBook fallback](mac-recheck.md): the nightly `mac-recheck` agent of `src/mac_recheck/`.
- [Hosted Linux run](hosted-run.md): `recorded-gate.yml` on a GitHub-hosted runner.
- [Comparing two recorded runs](timing.md): `timing compare` of `src/timing.rs`.
- [Build lifecycle](lifecycle.md): opt-in disposable local gate targets and retained QA builds.

The gate's directory belongs to `gate and CI` in the [zone map](../../docs/plan/write-zones.md),
a zone with one writer: one pull request at a time writes in it, and the Agent Orchestrator
lands such pull requests one at a time, the first of a batch first.

## Local command

Commit the source and fetch the base first. For a test-only run whose output is
not needed for manual QA, mark the new child target disposable. For a visual
QA build use the retain marker instead. From any worktree:

```sh
BEAMCRAFT_GATE_BUILD_PURPOSE=test/disposable cargo run --locked -p beamcraft-test-gate -- check
# Always run the entire workspace:
BEAMCRAFT_GATE_BUILD_PURPOSE=test/disposable cargo run --locked -p beamcraft-test-gate -- check --scope full
# An independent CLI implementation needs an explicit contract assertion:
BEAMCRAFT_GATE_BUILD_PURPOSE=test/disposable cargo run --locked -p beamcraft-test-gate -- check --scope cli --ui-independent-reason "The independent console command does not change UI-consumed options or JSON"
# Retain a built application for visual/manual QA:
BEAMCRAFT_GATE_BUILD_PURPOSE=qa/retain cargo run --locked -p beamcraft-test-gate -- check
# A gate outside the queue, the no-PR sync gate included, refuses to start on a machine over the
# admission ceilings (see "Memory pressure" in admission.md):
cargo run --locked -p beamcraft-test-gate -- check --scope full --staged-merge --guard
```

Use `--base REF` for a stacked PR; the default is `origin/master`. The branch must include
that base. The gate refuses dirty/untracked source and checks the snapshot again at completion.
It never formats or commits source on your behalf.

Export `BEAMCRAFT_CONFIG_DIR` to a fresh empty directory for any local test iteration: the
recorded gate refuses to read the user's real application configuration when one exists, and
UI tests fail loudly when they would touch it ([issue
#841](https://github.com/axisrow/BeamCraft/issues/841)). CI and fresh accounts without a real
configuration are unaffected.

### Automatic scope

`check` (or `check --scope auto`) chooses under the lock, including after a queue wait.
The runner prints the selection and reason before building. It checks every path from the
verified base to HEAD, including deletions and both sides of renames. Ordinary accompanying
Markdown is fine; contracts and agent instructions are not.

| Changes | Selected work |
| --- | --- |
| CLI tests or help alone | `cli`: CLI and USD worker, no UI build or tests |
| UI tests, panels or recognised UI presentation modules alone | `ui`: all UI tests and doctests, no CLI or worker tests |
| Both apps, shared code, command/reply bridges, manifests, build/CI settings, the gate, or uncertain paths | `full`: entire workspace |

For CLI implementation changes, paths alone cannot prove UI independence. Supply
`--ui-independent-reason "…"` only when UI-consumed commands, options and JSON are
unchanged. Without that assertion the automatic choice is full. An assertion cannot
override a shared path, dispatch entry point or screenshot bridge. Explicit `--scope cli`
always requires the reason. `--scope ui` checks UI eligibility too; an unsafe forced scope
fails before a build. Use `--scope full` when in doubt. Staged sync always requires full.

UI acceptance invokes the matching `beamcraft` and `beamcraft-usd-worker` executables.
The UI gate builds both binaries from this checkout, not their test targets, and records
a mandatory `ui-binaries` stage. A failed build cannot reuse an old sibling. Leave
`BEAMCRAFT_THEME` unset for any gate that runs UI tests.

The gate runs format validation, Clippy, a compiled nextest inventory, all selected ordinary
tests with `--no-fail-fast`, mandatory doctests, and documentation with warnings denied. CLI-only
selects the complete CLI package, including its real-binary integration targets, not one test
name. A selection without a library target (the CLI package ships none) has no doctests to run:
the doctest step passes vacuously and cargo's refusal stays in the stage's stderr log. Doctests
still run after ordinary test failures when preparation succeeded. Earlier
failures are retained even when a later command passes. Final runs never use the `fast` profile.

One crash-safe OS file lock is shared by worktrees through the user's cache directory (XDG
cache, LocalAppData, or home). Waiting does not consume test execution time. Use this runner
instead of concurrent manual heavy Cargo builds. Ctrl-C terminates supervised descendants and
leaves diagnostics; the lock is automatically released by the OS.

The output path printed on success is the versioned report under `target/test-gate/`. Each run
has a new directory with stdout/stderr logs and fresh JUnit evidence. `--report PATH` chooses
a new output directory. Reports include the exact commit/tree/base, native OS/architecture,
scope, tool versions, executed/expected test counts, individual stage statuses/times and, when
one was set, the job ceiling (see "Load on a shared machine").
Explicitly ignored tests are listed as coverage limits, not represented as executed passes.
Test builds omit debug symbols and incremental state, matching CI; debug assertions and
overflow checks remain enabled.
Child Cargo artifacts use `test-gate/target` below the selected Cargo target directory.
This keeps workspace builds from replacing the running `cargo run` wrapper or locking its
executable on Windows. CI extracts archives into the same directory layout.
Existing feature deferrals such as #763 are not silently re-enabled by this maintenance change.

## Publication and CI

Publish only after the exact committed snapshot passes:

```sh
cargo run --locked -p beamcraft-test-gate -- publish --report target/test-gate/RUN/report.json --pr NUMBER
```

`--repo owner/name` overrides the GitHub origin selection. Publication patches only the
delimited machine block in the description; it preserves human text and rechecks the current
PR head/base and local clean snapshot. No publication happens during `check`. A new commit or
base requires another local gate and publication. A PR edit no longer retriggers CI selection:
`ci.yml` does not trigger on the `edited` event. Both publication and CI repeat the scope
check; `scope_reason`, `cli_tested` and `ui_tested` distinguish testing a suite from merely
building a binary. The verdict also checks that the live PR still selects the same scope.

One command runs the landing instead of the hand order (issue #737, measure D5): `land` runs
gate, push, open and publish back to back, so the receipt reaches the description inside the
two-minute grace window of the CI run that the push itself started, and the first run stays green
without a rerun.

```sh
cargo run --locked -p beamcraft-test-gate -- land --report target/test-gate/RUN/report.json --pr NUMBER
```

Without `--report` the command runs the ordinary `check` first — scope, base, reason and queue
options carry over, and the queue's supervision re-executes `land` with its ticket, so the gated
child finishes the landing itself. With `--report`, the file must bind the current committed clean
HEAD, commit and tree, with its base an ancestor of HEAD, so a report recorded earlier on this or
another gate machine can land inside the window. The push is a plain `git push origin HEAD`, never
force. A detached HEAD, the base branch itself, a stale report, a moved live base and more than one
open pull request for the branch are refused loudly. Without `--pr NUMBER` the branch's one open
pull request is pinned, or created as a draft with `gh pr create --draft --fill` when none exists
(headless; refine the description afterwards with the machine block carried verbatim).

CI selects the quality lanes of `ci.yml`: in **axisrow/BeamCraft** they are Linux and
Windows for every valid receipt, including one from a Mac; other repositories select the
two systems other than the one tested locally. Ubuntu runs format and documentation
checks; both lanes run Clippy, fixture verification and boundary checks, and Clippy and
docs use the selected packages. WASM, licences and the cold release gate retain their
existing triggers. The verdict revalidates the original receipt OS separately because the
hosted matrix no longer identifies it.

The parallel platform workflow (`ci-platform.yml`) uses the same validated selection on
integration pushes, including the complete push range for narrow receipts. All three OSes
and all partitions remain required; nightly and manual platform runs are always full, and
UI archives carry both companion executables. The fork runs the Mac archive, six
partitions and native quality checks on one Mac. Its failures stay visible in Platform
tests and can be fixed in a follow-up PR. They do not hold up the main CI verdict.
Release checks remain unchanged. A local CLI-only receipt deliberately omits UI on that
native OS; the report and CI plan say so explicitly. Missing/stale/incomplete reports fail
the plan and the aggregate `CI verdict`, instead of silently choosing a default matrix.
Manual CI can name a source PR with the `pr_number` workflow input. GitHub does not attach a
dispatched run to that PR: its checks stay off the PR's check card, so they replace no failed
check of the PR's own run and never satisfy the required `CI verdict`.

A `pull_request` run starts before its receipt exists, because publication follows the push that
triggered the run. `ci-plan` keeps the event snapshot as the fast path and, when it holds no
receipt current for the run's head and base, polls the live description for at most two minutes
before failing; every attempt keeps the head/base/tree binding, and a window without a receipt is
a failure. A rerun (`run_attempt > 1`) replays the payload stored at the original trigger, so it
skips that snapshot and reads only the live description inside its own grace window. A run that
failed for want of a receipt is cured by publishing the receipt and then rerunning the failed jobs
of the PR's own run (`gh run rerun ID --failed`). Master pushes
and manual dispatches read the live description directly. Publication
fires nothing: `ci.yml` does not trigger on the `edited` event, so no receipt-bearing run follows
the first one and no run ends cancelled because of a publish; the first run finds the receipt
through its own grace-window poll, and publication verifies the stored block and fails loudly
instead of exiting silently without one.

Immediately before an authorized merge, recheck the published evidence from a trusted checkout.

```sh
cargo run --locked -p beamcraft-test-gate -- verify-pr --pr NUMBER
```

GitHub can keep returning the old base SHA in an open PR after the target branch advances.
`publish`, `ci-verdict` and `verify-pr` also read the target branch ref directly. A completed
CI run can predate a later base update. `verify-pr` checks the open PR's receipt, head tree,
scope and ancestry against the current target without modifying the PR. If the base moved,
update the PR branch, rerun the gate and publish the new report. Recheck if either ref moves.

Make `CI verdict` the required PR check and require branches to be up to date in the integration
branch's GitHub protection/ruleset. The verdict rechecks live head/base before it succeeds;
the repository rule also blocks previously completed green checks after a later base update.
Replace old per-platform CI requirements with the aggregate check; retain unrelated required
checks. An intentionally omitted OS cannot satisfy an obsolete per-platform requirement.
Preserve the repository's existing authorized sync push access when configuring that rule.

On integration, a merged PR's report is reusable only for an identical source tree. The no-PR
sync — an upstream-sync merge pushed straight to the fork's `master` (owner decision
2026-11-04), and the same flow toward upstream — uses `check --scope full --staged-merge`,
`sync-trailer` before commit and `verify-sync` before push. The one-line commit receipt binds
the staged tree and both actual merge parents. Do not hand-edit receipts. Release packaging and
cold release coverage remain unchanged.

The artifact builder uses `ci-archive --output DIR`; it supervises doctests and ships the
matching native gate executable beside the archive. `ci-test --archive PATH --partition I/N
--output DIR` validates the partition inventory and fresh JUnit evidence. `ci-plan` and
`ci-verdict` consume the GitHub event/needs context and fail closed.

## Fixed execution budgets

Nextest profiles enforce 120 seconds per test, 180 seconds per CI partition, 300 seconds per
local CLI run and 600 seconds per local workspace run. The one exception is versioned in the
profiles themselves: `.config/nextest.toml` gives the load-sensitive R01 bounding test
(`reference::a_reply_lists_a_bounded_number_of_foreign_prims_however_many_the_source_has`)
a 240-second budget, because it deliberately attaches a 9,500-prim source; every other test
keeps 120 seconds. The doctest command has a 120-second
watchdog, including compilation of examples after dependencies are prepared. Compilation,
downloads and archive extraction are outside nextest's runner-only JUnit time/global timeout;
build commands have a separate 45-minute watchdog. No automatic retries or timeout-as-pass.

UI acceptance requires both the matching CLI executable and a native/software adapter.
On headless Linux, install Mesa software Vulkan. Missing prerequisites fail instead of returning
an apparently successful `SKIP`. Run fixtures under their own isolated cache/target directories;
the tool's conformance tests verify real failures, doctests, timeouts, descendant cleanup,
cross-worktree exclusion and a CLI-only workspace whose UI build intentionally refuses to run.

A machine that cannot meet these budgets is refused before any stage runs: on macOS the runner
probes Low Power Mode (`kern.lowpowermode`, falling back to `pmset -g`) before queueing and again
under the lock after a queue wait, and answers "machine appears throttled; record the gate on
normal power" in seconds instead of killing a half-consumed run at the global budget. An
unreadable probe never refuses. `BEAMCRAFT_GATE_TEST_THROTTLED` simulates the refusal in the
conformance fixtures; it can only add a refusal, never mask a real probe.

## Load on a shared machine

A full gate saturates a desktop for a few minutes. Two runner settings keep an interactive
session responsive while the gate keeps every core; neither changes what a gate verifies, and
no budget moves.

- **Children run below interactive work.** Every command the runner starts (format, Clippy,
  nextest, doctests, docs) and everything those commands start inherits it: on macOS the child
  is clamped to utility QoS with `taskpolicy -c utility`, on other Unix systems it runs with
  `nice -n 10`, on Windows with the below-normal priority class. Measured on the shared Mac
  (Apple M5, 4 performance and 6 efficiency cores) with ten CPU-bound processes: a
  normal-priority thread waking every 2 ms waited 3.2 ms at the median without the setting and
  3.0 ms with `nice -n 10`, against 0.5 ms, the idle figure, with the utility clamp, which cost
  ten CPU-bound processes 20% of their throughput in the same experiment. macOS schedules by QoS
  class, so niceness alone is not enough there. `taskpolicy -b` gave the same latency at 28%
  throughput (efficiency cores only) and would not fit the test budgets. The setting keeps the
  owner's session responsive; it does not make a gate faster than a neighbour's build, because
  a lowered gate yields to every normal-priority process, a colleague's build included. Beside a
  saturating targeted test run, one cold gate took 80 s for Clippy instead of 22 s, was still
  building its nextest inventory at 340 s instead of 62 s when it was stopped, and took 90 s for
  documentation instead of 5 s; beside another gate's test stage this tool's own conformance
  fixtures took 50 s and 76 s instead of 2.6 s and 7.7 s, against their 120-second budget. The
  quiet-window discipline stays. The clamp also costs on an otherwise idle machine: there a cold
  gate took 43 s for Clippy, 138 s for its nextest inventory, 323 s for its tests and 520 s in
  total, against 25 s, 142 s, 257 s and 434 s unclamped on the same master, while a
  normal-priority thread kept its idle wake-up latency of 0.5 ms instead of 2-5 ms.
- **`BEAMCRAFT_GATE_MAX_JOBS=N` caps concurrency.** A `check` then limits Cargo's build jobs
  (`CARGO_BUILD_JOBS`) and nextest's test threads (`-j N`) to N. Unset or empty keeps both
  tools' defaults, so nothing changes for anyone who does not opt in. Any other value must be a
  positive integer; a mistyped ceiling stops the gate before it builds anything instead of
  silently lifting it. The report records the ceiling as `max_jobs` when it is set and omits
  the field when it is not, so the receipt of an uncapped gate is unchanged.

The ceiling trades wall time for headroom, and a capped run must still meet the same fixed
budgets. Replaying the per-test times of one full local run (3,335 tests, 225 s with ten
threads) gives about 285 s with eight threads, 365 s with six, 440 s with five and 550 s with
four, against the 600-second budget: four leaves no margin on this machine. A cold run with six
threads and the clamp then measured 386 s for the stage. Leave roughly a third of the logical
cores free, for example `BEAMCRAFT_GATE_MAX_JOBS=6` on ten.

```sh
BEAMCRAFT_GATE_MAX_JOBS=6 cargo run --locked -p beamcraft-test-gate -- check
```

These settings cover the runner's children. `cargo run` builds the runner first, a short build
outside them; to lower that build as well, start the runner under the same policy, for example
`taskpolicy -c utility cargo run --locked -p beamcraft-test-gate -- check`.
