# BeamCraft recorded test gate

Development-only Rust tool, MPL-2.0, never shipped with the applications. This
runner replaces the literal-Cargo rule.
Requires Rust 1.96+, Git and cargo-nextest **0.9.149**; report publication/CI discovery also
requires an authenticated `gh` CLI. No Python or native GUI dependency is used by this tool.

## Local command

Commit the source and fetch the base first. From any worktree:

```sh
cargo run --locked -p beamcraft-test-gate -- check
# Always run the entire workspace:
cargo run --locked -p beamcraft-test-gate -- check --scope full
# An independent CLI implementation needs an explicit contract assertion:
cargo run --locked -p beamcraft-test-gate -- check --scope cli --ui-independent-reason "The independent console command does not change UI-consumed options or JSON"
# A gate outside the queue, the no-PR sync gate included, refuses to start on a machine over the
# admission ceilings (see "Memory pressure"):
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

On a Mac with several users or agents, follow the [cloud and Mac rollout](mac/README.md).
The optional system dispatcher puts builds, full gates and diagnostics across all registered
accounts and worktrees in one queue. The terminal hook also routes ordinary project Cargo
commands. The separate per-user queue described below remains available on other machines.

One crash-safe OS file lock is shared by worktrees through the user's cache directory (XDG
cache, LocalAppData, or home). Waiting does not consume test execution time. Use this runner
instead of concurrent manual heavy Cargo builds. Ctrl-C terminates supervised descendants and
leaves diagnostics; the lock is automatically released by the OS.

The output path printed on success is the versioned report under `target/test-gate/`. Each run
has a new directory with stdout/stderr logs and fresh JUnit evidence. `--report PATH` chooses
a new output directory. Reports include the exact commit/tree/base, native OS/architecture,
scope, tool versions, executed/expected test counts, individual stage statuses/times and, when
one was set, the job ceiling (see "Load on a shared machine").
The runner matches each binary and test name to its JUnit outcome and rejects missing,
duplicate, skipped, retried and unexpected cases. A full run checks the exact ignored set
against `.config/ci-ignored.txt`. Every gate supplies private settings to tests and doctests.
Each of these stages also gets a fresh OS temporary directory, removed after its
children exit. Long-lived hosts recycle process IDs. A leftover project from an earlier
test must never turn a later setup into a duplicate-project error. This isolation leaves
the evidence and the compiled dependencies in place.
Test builds omit debug symbols and incremental state, matching CI; debug assertions and
overflow checks remain enabled.
Child Cargo artifacts use `test-gate/target` below the selected Cargo target directory.
This keeps workspace builds from replacing the running `cargo run` wrapper or locking its
executable on Windows. CI extracts archives into the same directory layout.
The runner strips its own `CARGO_PKG_*` and `CARGO_MANIFEST_*` variables before invoking
Cargo. Each crate still gets its own metadata. Switching between a direct invocation
and `cargo run` then leaves IFC's version fingerprint intact.
Existing feature deferrals such as #763 are not silently re-enabled by this maintenance change.

## Comparing full runs

Build the candidate runner once and invoke its absolute path on *both* clean revisions.
Use the same machine, toolchain, dependencies, job limit, power mode and foreground workload.
Pick new output directories outside both checkouts. The candidate must understand the profiles
and allowlist in the older checkout.

```sh
cargo build --locked -p beamcraft-test-gate
gate="$PWD/target/debug/beamcraft-test-gate"
runs=$(mktemp -d)
export CARGO_BUILD_JOBS=2 BEAMCRAFT_GATE_MAX_JOBS=6
(cd "$BASELINE_WORKTREE" && "$gate" measure --output "$runs/before")
"$gate" measure --output "$runs/after"
"$gate" compare --before "$runs/before" --after "$runs/after"
```

Each series takes one warm-up and five fresh full measurements, each at its own fixed SHA.
The example uses the limits for the 10-core Mac. Use the same values for both revisions.
Run the executable directly from a normal terminal so the supervisor keeps its original
priority. The child checks enter the Mac dispatcher if installed.

- `active-ms` measures time from admission through report generation. Explicit report
  paths force execution even with managed reuse enabled. Queue time is excluded.
- `resources.json` records peak load, swap, compressor use and the macOS pressure level.
  A sensor that never returned a reading is marked `null`.
- `responsiveness.json` records how late the supervisor woke up during the run, beyond
  its normal 20 ms sleep. Compare the median, 95th and 99th percentiles and the maximum
  in microseconds alongside actual keyboard and editor responsiveness. A supervisor
  started under the dispatcher inherits utility priority and is marked accordingly.
- `context.json` identifies the runner, available CPU count and build environment.
  Environment values are hashed together to avoid recording credentials.

`compare` verifies the context, reports, inventories, ignored set and twelve distinct nextest run IDs.
It reports the highest observed swap, compressor use, macOS pressure level, 99th percentile
and maximum wake-up delay across the five measured runs. A missing reading in any of them
gives a `null` peak. It permits added gate tests and requires every original product case.
A failed trial stops the series with its logs intact. A median over 300 seconds is reported
as a missed performance target. The correctness verdict and all execution budgets remain
independent of that target.

Use [`timing compare`](#comparing-two-recorded-runs) on a pair of run directories to
inspect individual stages and test names. For example, after checking both series,
`"$gate" timing compare "$runs/before/1" "$runs/after/1"` explains the first pair.
Use the five-run medians to assess the change.

## Publication and CI

With the hosted pilot enabled, opening or updating a PR starts its full gate in CI.
See [Hosted Linux gate](#hosted-linux-gate). The following publication command is for
the existing local receipt flow.

Publish only after the exact committed snapshot passes:

```sh
cargo run --locked -p beamcraft-test-gate -- publish --report target/test-gate/RUN/report.json --pr NUMBER
```

`--repo owner/name` overrides the GitHub origin selection. Publication patches only the
delimited machine block in the description; it preserves human text and rechecks the current
PR head/base and local clean snapshot. No publication happens during `check`. A new commit or
base requires fresh evidence. A PR edit no longer retriggers CI selection:
`ci.yml` does not trigger on the `edited` event. Both publication and CI repeat the scope
check; `scope_reason`, `cli_tested` and `ui_tested` distinguish testing a suite from merely
building a binary. The verdict also checks that the live PR still selects the same scope.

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
Manual CI can name a source PR with the `pr_number` workflow input.

In local receipt mode a `pull_request` run can start before publication. `ci-plan` keeps the event snapshot as the fast path and, when it holds no
receipt current for the run's head and base, polls the live description for at most two minutes
before failing; every attempt keeps the head/base/tree binding, and a window without a receipt is
a failure. A rerun (`run_attempt > 1`) replays the payload stored at the original trigger, so it
skips that snapshot and reads only the live description inside its own grace window. Master pushes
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

## Legacy nightly Mac recheck for axisrow/BeamCraft

This independent diagnostic concerns integrated master. Use the
[isolated idle fallback](mac/README.md#idle-fallback) for a queued PR. During migration
uninstall copies predating the system dispatcher before enabling it. An updated recheck
joins the same idle slot for manual and scheduled runs on a managed Mac.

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
an interrupted attempt. Manual runs bypass the nightly window. System admission still applies.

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

## Hosted Linux gate

Enable the repository variable `BEAMCRAFT_CLOUD_GATE=true` only after measuring the
candidate and staging the migration. Leave it unset to keep the current local receipt
flow. The pilot runs `check --scope full` on the exact PR head using Ubuntu, Rust 1.99.1,
cargo-nextest 0.9.149 and Mesa. The head must include the current base. Both planning
and the final CI verdict use the same verified data and recheck live refs. No manual
second workflow dispatch is needed in this mode. Platform and quality checks stay in place.

Only compiled dependencies are shared under a key covering the compiler, target, manifests,
lockfile, configuration, selected features and flags. Reuse of a *result* requires the
latest matching CI attempt to have succeeded for the same PR, head, tree, base, runner
image, Mesa and build configuration. The runner verifies the original full report, JUnit
and inventory again. A missing, stale or invalid artifact results in fresh work. A requested
full rerun bypasses reuse. The job summary names the prior run on a hit.

Jobs executing PR code have read permissions. After CI succeeds, `publish-gate.yml` builds
the publisher from the default branch without PR caches and reads the artifact as data.
It checks the source workflow, PR association, head, tree, base, ancestry and test evidence
before replacing the delimited block in the open PR description. Publication errors stay
visible in the separate workflow. Check the stored receipt with `verify-pr` before merging.
The writer never checks out a PR or runs its binaries. Review CI and test changes carefully,
since a PR author can change the code that produces its evidence.

For an explicit fresh run or to recover a missing publication, dispatch from trusted master.

```sh
gh workflow run recorded-gate.yml --ref master -f pr_number=NUMBER
```

With the pilot **off**, a self-test runs on changes to the hosted producer. After a successful
manual publication, rerun a CI check that already exhausted its receipt window. Cloud review,
activation checks, the Mac fallback and rollback are described in the [rollout](mac/README.md).

## Comparing two recorded runs

`timing compare` reads two runs and prints what moved. A run is the directory the gate wrote or
its `report.json`; the hosted run keeps its directory as the artifact
`recorded-gate-evidence-<run>-<attempt>`. Nothing is written or kept, and the same two runs
always print the same text.

```sh
cargo run --locked -p beamcraft-test-gate -- timing compare target/test-gate/RUN-A target/test-gate/RUN-B
```

The stage walls of both runs always print, each tests stage against its budget. The per-test
part follows only for two green runs of one OS, architecture, scope, job ceiling and compiler.
A run without JUnit evidence, one that is incomplete, timed out, killed, failing or skipped, and
one of another profile end the command with `comparison skipped` and a non-zero exit: an
incomplete run is never a fast one.

- **Read the stage time alongside the individual timings.** The command separates the
  common, added and removed tests. Summed case durations divided by the slot count only
  approximate elapsed time when each case occupies one slot. A test running multiple
  workers can reserve several slots and still have just one duration in JUnit.
- **One run is worth little.** Gates of one and the same tree differ by 27 % or more in their
  tests stage, once by 2.15× ([issue #888](https://github.com/axisrow/BeamCraft/issues/888)).
  A single-run wall is read against a ±30 % noise floor, and a same-tree difference is noise.
  Conclude from medians of at least three runs.
- **Listed tests are candidates, not verdicts.** One test moves by tens of percent on identical
  content. A crate whose demand sits above every quiet baseline run, confirmed by a
  package-only A/B of the two trees in one calm window, is the evidence to look for.

The command reads the evidence that is kept; it records nothing across runs.

## Fixed execution budgets

Nextest profiles enforce 120 seconds per test, 180 seconds per CI partition, 300 seconds per
local CLI run and 600 seconds per local workspace run. The existing exact-name exceptions in
`.config/nextest.toml` retain their 240-second budget. The doctest command has a 120-second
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

A full gate can saturate a desktop for several minutes. Scheduling controls leave room
for foreground work while preserving all tests and execution budgets.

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
  (`CARGO_BUILD_JOBS`) and nextest's test threads (`-j N`) to N. A lower positive
  `CARGO_BUILD_JOBS` is respected when starting each stage. Unset or empty keeps both
  tools' defaults, so nothing changes for anyone who does not opt in. Any other value must be a
  positive integer; a mistyped ceiling stops the gate before it builds anything instead of
  silently lifting it. The report records the ceiling as `max_jobs` when it is set and omits
  the field when it is not, so the receipt of an uncapped gate is unchanged.
- **Nextest accounts for concurrent CLI workers.** The
  [thread overrides](../../.config/nextest.toml) reserve two to four slots for cases
  that can run several commands together, including cases with a coordinator and two
  clients. The concurrent writes in each case still run together. In five alternating
  pairs on Linux at `61d3f786`, the same 64 CLI cases at `-j 6` peaked at 13–14
  live CLI processes with one slot per case and six with the overrides. Median elapsed
  time went from 104.9 to 108.1 seconds. These are measurements of those cases only.
  Plain libtest does not read nextest configuration. In three pairs on the same
  `writer_acceptance` binary, six libtest threads peaked at 13 CLI processes and two
  threads peaked at six. The [managed Mac client](mac/README.md) caps them separately.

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

## Gate queue

By default `check` ignores all tickets, even in a shared cache, and takes only the existing
`heavy.lock`. The no-PR `--staged-merge` sync never queues. To opt in all linked worktrees
of a clone for Agent Orchestrator (AO), the owner can set:

```sh
git config --local beamcraft.gateQueue true   # false to disable
```

Only a nonempty `AO_SESSION_ID` and that clone-local setting enable automatic waiting;
GitHub Actions, a global setting and a plain terminal do not. Use the same launcher and
cache home across workers. No agent dispatch or per-worker monitor is required.

```sh
# One run with scheduling, independent of the setting:
cargo run --locked -p beamcraft-test-gate -- check --wait
# Reserve a place, wait to prepare a checkout, inspect without joining, cancel:
cargo run --locked -p beamcraft-test-gate -- queue
cargo run --locked -p beamcraft-test-gate -- queue --wait
cargo run --locked -p beamcraft-test-gate -- queue --list
cargo run --locked -p beamcraft-test-gate -- queue --release
```

- **Order.** One request per worktree in `<cache home>/.beamcraft-test-gate/queue/`,
  beside the per-user lock, not a system-wide /tmp directory. A short `queue.lock`
  serializes changes. `queue --wait` lets you sync before `check --wait`; a reservation
  preserves arrival order but never blocks ready checks. Stop an active check with Ctrl-C.
- **Admission.** The oldest ready participant wins. Only one waiter samples the machine on Linux
  and macOS: three probes 30 s apart under the load and memory ceilings below. Windows skips
  probes; `--no-quiet-window` requires the owner's order. A candidate tries `heavy.lock`,
  rechecks eligibility and ownership, and yields without losing its place if conditions changed.
  Nonparticipants still take the same lock but do not follow FIFO. Each stage inherits
  the empty lock file as stdin so runner exit alone does not release a live stage's lock.
- **Liveness.** An OS lease identifies the live command. Its control loops touch the
  request about every 5 s. After `BEAMCRAFT_GATE_QUEUE_STALE_SECS` of observed silence
  (default 600, minimum 60), the supervisor stops only its own child tree. Sleep resets
  the timer. Peers reclaim abandoned leases and expired reservations, never kill by PID.
  `--list` ends with the recent queue exits (release, expired reservation, lost lease),
  so a vanished request needs no guesswork, and each request shows its branch, worktree
  and an optional session label: provenance for people, never an ownership key — the OS
  lease stays the ownership proof.
- **Timing.** Read-only `queue --list` shows position, heartbeat, wait reason and separate
  run time. ETA excludes load wait and uses median occupancy of the last five successful
  full runs (stage time for old records; 12 min without history). `runs.log` records total
  wait, load wait, occupancy and stage time. Warnings flag tests over 60 s and stage totals
  above 1.5 times the recent median for that scope.

### Memory pressure

Load is what a waiter sees; memory is what kills a run. Every recorded budget death on the
shared machine ran with the compressor holding 6–11 GB
([issue #870](https://github.com/axisrow/BeamCraft/issues/870),
[issue #876](https://github.com/axisrow/BeamCraft/issues/876)). Admission samples the load
averages, the compressor and the swap, and a failed run is named for what killed it.

- **The probe.** The same three probes 30 s apart are calm only when `load1 < 8`, `load5 < 10`,
  the compressor is below its ceiling **and** swap in use is below its ceiling. A hot reading of
  any of them resets the streak; the gate keeps its place, and the log names every ceiling the
  reading crossed:
  `gate: memory pressure: compressor 10.40G, over the 10.00G ceiling (load 1.20/2.30), holding; 0 of 3 calm probes`.
  `queue --list` shows that waiter as `waiting for memory pressure to ease: compressor 10.40G,
  over the 10.00G ceiling`. The compressor comes
  from `vm_stat` on macOS (`Pages occupied by compressor` times its page size); swap from
  `sysctl vm.swapusage` on macOS and `/proc/meminfo` on Linux. Where a reading cannot be taken
  it is no evidence of pressure, as on Windows, which has no probe.
- **Why the load band sits at 8/10.** The ceilings are calibrated for a machine that works
  while it builds ([issue #882](https://github.com/axisrow/BeamCraft/issues/882)): the owner's
  interactive desktop holds load 7–16 during the workday, and the original band of
  `load1 < 4`, `load5 < 5` was calibrated for a dedicated build machine, so the calm window
  never opened and gates queued for hours. It is safe at 8/10 because the heavy phase runs
  below interactive priority ("Load on a shared machine" above): an admitted gate shares the
  CPU with foreground apps instead of starving them. On a quiet machine — a dedicated build
  box, a night schedule — an operator tightens the band back down in `BEAMCRAFT_GATE_ADMISSION`.
- **What each reading can and cannot tell.** On the shared Mac, the three readings mislead in
  three different directions (measurements of 2026-12-21):

  | Reading | What it showed | Failure mode |
  | --- | --- | --- |
  | Compressor | 6–11 GB in every recorded budget death; 8–9 GiB on an idle machine (measured 2026-12-21/22) | barely separates a death from an idle day: the bands overlap, so its ceiling sits above the idle band and only a reading no idle machine reaches holds a gate; calibrate it per machine |
  | Swap in use | 11–13 GiB while the machine sat idle; the recorded deaths ran at 11–14 GiB | cannot tell a death from an idle day: stale pages keep swap high for hours, so a low ceiling holds every gate while nothing is wrong |
  | Free memory (`memory_pressure -Q`) | 35% free while the compressor held 10.4 GiB and the machine was killing runs | lies when the compressor is large: compressed pages stay occupied but the percentage counts them as headroom |

  The compressor is therefore the primary ceiling, at 10 GiB by the owner's calibration of
  2026-12-22 — the measured idle band of 7.83–9.09 GiB rules out anything lower. Swap stays as
  the passive second at 13.5 GiB, above the idle band, which only real starvation crosses —
  such as the run of 2026-12-21 that peaked at 14.24 GiB with 16 tests killed and none failing
  on its own. Neither ceiling proves what killed a run on its own; judged together with the
  budget kills, they stop admitting gates into conditions that kill them.
- **One setting for the ceilings.**
  `BEAMCRAFT_GATE_ADMISSION="load1=8,load5=10,compressor=10G,swap=13.5G"`. Each pair replaces one
  default; `compressor` and `swap` are byte counts with an optional `K`, `M`, `G` or `T`. A name
  or a value the gate does not recognise stops it instead of lifting a ceiling. The
  `peak_compressor` and `peak_swap` fields of each `runs.log` line show what gates actually
  ran at.
- **The outcome.** A run that fails with its tests stage the only one that failed, every failing
  case a kill (JUnit `test timeout`, or `test abort` naming SIGTERM or SIGKILL), and either peak
  over its ceiling is recorded as `memory_pressure` in its `runs.log` line and answers
  `memory pressure: 6 test(s) were killed at their budget and none failed on its own, while memory peaked at compressor 9.15G and swap 12.01G`
  instead of a generic `unsuccessful gate step: tests`. The peaks are sampled while the stages
  run, not after the kills freed the memory. Anything else stays a failed gate, whatever the
  machine was doing: a real failure, a crash (`test abort` with another signal), or a failed
  lint or doc beside the kills.
- **Gates outside the queue.** The no-PR sync gate (`check --scope full --staged-merge`) never
  queues and had no quiet window at all. `--guard` gives it the same ceilings as one reading
  before the heavy lock: over a ceiling it refuses in seconds with the same verdict and
  `no stage was started`; below all of them the gate is what it always was. It does not wait.

`BEAMCRAFT_GATE_TEST_SWAP_USED=14G` and `BEAMCRAFT_GATE_TEST_COMPRESSOR_USED=8G` simulate swap
in use and the compressor for the conformance fixtures. They can only add a hold or a refusal,
never mask a reading.
