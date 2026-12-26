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

## Optional MacBook fallback for axisrow/BeamCraft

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

## Hosted Linux run for axisrow/BeamCraft

`.github/workflows/recorded-gate.yml` runs the same recorded gate on a GitHub-hosted
`ubuntu-latest` runner, for a branch whose owner cannot run it on the Mac. Nothing in the gate
changes: `check --scope full` with its fixed budgets, then `publish`, and only after the gate
passes. A pull request that changes the workflow gates its own head the same way; no other
pull request runs it.

```sh
gh workflow run recorded-gate.yml --repo axisrow/BeamCraft --ref master -f pr_number=NUMBER
# Only after the receipt is in the pull request description:
gh run list --repo axisrow/BeamCraft --workflow ci.yml --branch BRANCH --event pull_request
gh run rerun --repo axisrow/BeamCraft RUN_ID --failed
```

`BRANCH` is the gated pull request's own branch. The commands name the fork because `gh` does
not: in a checkout with more than one remote and no default set, it picks the repository itself,
and on 2026-12-26 the dispatch without `--repo` went to `Apibim-com/BeamCraft`, where the workflow
does not exist. The gated head must already contain the tip of `master`, because the gate refuses
a head that does not include its base; merge `master` first. The receipt lands in the PR
description as the `beamcraft-test-gate:v1` block. Publication edits that description, so a later
edit of the description removes the receipt unless the block is carried over verbatim.

The `CI` run that the push starts for the PR fails by design at `validate local test report`:
that job polls the live description for a receipt for two minutes and no longer, while a cold
gate takes longer. Publication starts no new run, so rerun the failed jobs of that run. `RUN_ID`
is its id, the newest in the list, and its head is the gated head. The rerun is a second attempt:
it replays the payload stored at the trigger, so it skips the snapshot and reads only the live
description, inside the same two-minute window. It is the rerun that puts green checks on the PR.

Dispatching `ci.yml` with `--ref BRANCH -f pr_number=NUMBER` is no substitute. That run reads the
published receipt and can pass, but GitHub does not attach it to the PR: its checks never reach
the PR's check card. The card keeps what the push run left, `validate local test report` and
`CI verdict` failed and the jobs that need the plan skipped, and the PR stays red or UNSTABLE
until its own run is rerun.

Measured cold, without a cache, on 2026-12-24: the whole gate took 13 and a half minutes, and
its tests stage 410 of the 600-second budget.

The workflow grants its job `contents: read` and `pull-requests: write`. Only the publication
step needs the write scope; it uses the default `GITHUB_TOKEN` through `GH_TOKEN`. The checkout
keeps no git credentials, because the job runs the pull request's own code: the base fetch and
the gate are anonymous on a public repository.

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

- **The wall is demand over busy slots.** With N jobs the tests stage takes about the summed
  test time divided by N. A wall that moved therefore means the demand moved, in the common
  tests or through new and removed ones, and the command separates the three.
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
