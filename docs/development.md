# Development

Requires stable Rust 1.96 or newer (`rustup update stable`).

## Build and test

```sh
cargo build --workspace
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p beamcraft-cli -- --version
```

### The recorded gate

The [recorded gate policy](plan/test-gate.md) supersedes the literal-Cargo rule from #346.
Commit the source, fetch the integration base, and run:

```sh
cargo run --locked -p beamcraft-test-gate -- check
# Independent CLI-only changes, with unchanged UI-consumed commands/options/JSON:
cargo run --locked -p beamcraft-test-gate -- check --scope cli --ui-independent-reason "..."
```

The runner performs non-mutating format validation, Clippy, an unfiltered nextest 0.9.149 run,
mandatory doctests and documentation with `RUSTDOCFLAGS="-D warnings"`. Automatic selection
uses the whole diff: CLI tests/help omit UI; independent UI changes test only UI, with the
matching CLI and worker binaries. Other CLI implementations require an independence reason
to narrow. Shared, mixed or uncertain changes run the workspace. Force it with `--scope full`.

The source must be committed and unchanged throughout verification. One native file lock
serializes heavy local gates across worktrees; do not launch other manual heavy builds beside
a gate. Queuing is optional. Use `check --wait` for one run or opt a clone's AO workers in
with `beamcraft.gateQueue=true`; see "Gate queue" in the runner guide for setup and handoff.
Logs and the versioned report are retained under ignored build
output, with original exit statuses and fresh inventory/JUnit evidence. Ordinary-test failures
do not suppress doctests when preparation succeeded. A later success never erases an earlier
failure.

Execution budgets are 120 s per test, 180 s per CI partition, 300 s per local CLI run, 600 s per
local workspace run and 120 s for the doctest command. The one exception is versioned in
`.config/nextest.toml`: the load-sensitive R01 bounding test in `apps/beamcraft-cli` gets 240 s
(see [the gate policy](plan/test-gate.md)). Nextest timing excludes compilation,
downloads, archive extraction and runner wait. Doctests include compilation of examples after
dependency preparation. Timeouts fail and terminate descendants; no automatic retries or
budget increases. See [the runner guide](../tools/test-gate/README.md) for installation,
publication, sync and diagnostics.

Publish the successful report explicitly:

```sh
cargo run --locked -p beamcraft-test-gate -- publish --report target/test-gate/RUN/report.json --pr NUMBER
```

CI validates the current head/base/tree and runs the quality lanes on the two other OSes;
the platform track runs the same selection on integration pushes and the whole workspace
nightly and on dispatch. Missing/stale reports fail the
aggregate `CI verdict`. Integration reuses a PR result only for the identical source tree; a
sync merge binds its full native gate to the merge tree and lands as a direct push to `master`
(`AGENTS.md` §7). Release packaging is unchanged.

### Iteration runs

[cargo nextest](https://nexte.st) runs ordinary tests both in the recorded gate and during
iteration. Install the pinned version with `cargo install cargo-nextest --version 0.9.149 --locked`.
A standalone nextest invocation does not include doctests or produce the gate receipt.

```sh
# Inner loop: workspace libs and the quick CLI suites (~80 s warm on the reference Apple M5).
cargo nextest run --profile fast

# One crate, suite or test while working on it.
cargo nextest run -p beamcraft-cli -E 'test(/^numbering::/)'
```

Use `--no-fail-fast` for whole-workspace iteration sweeps. A sweep is not the full suite:
nextest does not run doctests, so pair `cargo nextest run --workspace --no-fail-fast` with
`cargo test --workspace --doc`, and read the verdict from redirected output rather than a
pipe — `tail` and `head` hide the exit code. Use the recorded runner for the final result,
including doctests and source identity.

The `fast`
profile (`.config/nextest.toml`) skips the IO-heavy integration suites that keep the inner
loop's remaining serial mass near ~800 s — about 80 s of wall clock warm on the reference
Apple M5 (re-measured 2026-11-01 with interleaved A/B runs,
[issue #285](https://github.com/axisrow/BeamCraft/issues/285)): in `beamcraft-cli`
`export_ifc`, `numbering_approval`, `numbering`, `libraries`, `environments` and `pick`; in
`beamcraft-host` `recovery`, `revision` and `compaction`. `environments` stays out for its
30-64 s tail even at a ~38 s median. The kernel's `g09_budget_fuzz` and `g05_profile_extrusion`
fell to 12-16 s of serial time after the one-binary consolidation and run in the inner loop
again. Longer cli suites such as `alpha_scenario_expanded`, `offline_clients`, `reference`,
`bolt_groups` and `rebase` measured wall-neutral in the loop — they fill parallel slack — so
excluding them would buy no time and lose signal; cutting the wall further needs less serial
work, not a longer exclusion list. Wall clock degrades to 110-140 s under unrelated machine
load, not under suite growth. Nothing is removed or permanently skipped: the unfiltered
`default` profile and CI always run everything, and an explicit command-line filter overrides
the profile's `default-filter`.

Each crate's integration suites build into one test binary, one module per suite file, so they
link once and `cargo test` runs all their cases on one thread pool: `cli` (`beamcraft-cli`),
`ui` (`beamcraft-ui`), `kernel`, `steel`, `engine`, `host` and `layer_engine`. Run one suite with
`cargo test -p beamcraft-cli --test cli -- <suite>::` or
`cargo nextest run -p beamcraft-cli -E 'test(/^<suite>::/)'`, and list a new suite file in the
binary's root file (`tests/cli.rs`, `tests/ui.rs`, ...); a guard test in each fails when a suite
file is not listed. `macos_icon` checks the desktop app's icon and `cancel` relies on being
alone in its process, so both stay their own targets. Linking the GUI stack once instead of once
per suite matters most: the workspace's 74 test binaries became 33, and the nextest archive that
each CI shard downloads shrank by about 30 % (measured when the count went from 73 to 31).

The drawn-grid viewport controller test requires a native wgpu adapter and fails explicitly if
none is available. On a headless Linux worker, Mesa's software Vulkan driver (`mesa-vulkan-drivers`)
can provide it; a physical GPU or display server is not required. The Vulkan loader must be able
to find the driver and its ICD configuration. Build `beamcraft-cli` before running the UI's
real-binary grid integration tests, which also fail when that executable is missing.

### What each layer tests

- **Unit tests** sit as `#[cfg(test)]` modules next to the code and pin engine invariants:
  millimetres and radians inside the engine, right-handed coordinates with Z up, conversion
  only at the UI and IO edge.
- **Integration tests** live in a crate's `tests/` directory and drive its public API only.
- **CLI end-to-end tests** drive `beamcraft-cli` (headless first, `AGENTS.md` §3): a feature an
  agent or a script needs is asserted through a real command — stdout, stderr, exit code and
  the store it writes; window-only interactive assistance has no CLI command and is covered by
  the UI screenshot tests.
- **UI tests** are screenshot tests through `run_ui` and the `egui_wgpu` readback; kittest is
  not used because it pulls in accesskit, which is disabled by owner decision.
- **Doc tests** keep the `///` examples of the public API compiling.
- **Schema stability:** a new `ElementKind` must also update `SCHEMA_DESCRIPTOR` and pass the
  strips screenshot tests in `beamcraft-ui`. The kind registry is closed: adding or removing a
  kind needs a new vocabulary version ([F10 vocabulary
  contract](contracts/f10-domain-vocabulary-v0.1.md), section 2.1).

**A shared test helper changes additively.** A helper of a crate's `tests/support`, and any other
test helper that a later change may call as it is (another suite, an open branch, or upstream's
next edit of the same file), keeps its old name and signature when its arguments or behaviour
change. The change gets a new name; the old one stays beside it as a wrapper marked
`#[deprecated(note = "…")]` and `#[allow(dead_code)]` until a sync wave has delivered the new
name upstream. The pull request moves its callers to the new name at once, because the gate's
Clippy runs with warnings denied: it refuses a call of the wrapper as deprecated and an uncalled
wrapper as dead code, which is what the second attribute is for. Git merges text, so a caller
written against the old form arrives in a clean merge. With the old name kept, that caller still
compiles and runs, and the gate refuses it with a lint that names the replacement; with the
signature changed in place it is a compile error in the merged tree, and where the old call still
compiles it is a silent change of meaning. In the sync of
2026-12-24 ([#891](https://github.com/axisrow/BeamCraft/pull/891)) upstream's new test in
`apps/beamcraft-cli/tests/a13.rs` called `authored_text` with the reply that
[#889](https://github.com/axisrow/BeamCraft/pull/889) had removed from the helper the same
day: the merge was clean, the merged tree did not compile, and the call was adapted by hand in a
file upstream owns.

### Acceptance first

The acceptance criteria of a feature or a fix are formulated before the implementation: the
observable fact that proves the work, and a method proportionate to it — a visual change by a
real screenshot, an interactive element by a real click, a CLI change by the command's stdout,
stderr and exit code, business logic by a behavioural test of the new effect. Tests cover
behaviour and refusals, not a getter beside its setter; invalid input produces an error, never
a panic, and the tests assert that. Fixtures stay deterministic: seed the RNG before creating
the workspace, keep temporary names unique per process (the fixture-name collision fix,
PR #157), and never wait with sleeps — wait on the condition.

## Faster test execution

The test profile optimizes only `beamcraft-geom`, `beamcraft-model`, `beamcraft-kernel`,
`steel` and `openusd`. These libraries handle the repeated geometry certification, blob hashing
and USD parsing in the integration tests; the first four sit at level 1, while `openusd` sits
at level 3 because every CLI/store command re-parses the whole revision layer stack and the
per-element cost of that parse (SDF path validation and friends) dominated the write-path
profile — ~16 ms per stored element per command at level 1 against ~3.7 ms at level 3, which
took the full unfiltered workspace run from ~200 s to ~115–130 s warm on the reference Apple
M5 ([#285](https://github.com/axisrow/BeamCraft/issues/285), 2026-11-01). Other workspace
packages, GUI dependencies and host
build tools keep Cargo's default optimization settings. Debug assertions and overflow
checks remain enabled, and the test cases, fuzz seeds, iteration counts and independent oracles
are unchanged. The first test build recompiles the selected libraries and their dependants;
subsequent runs reuse those artifacts. Development and release profiles are unaffected.
`cargo test --workspace` remains supported and uses the same optimized test libraries.
CI's test archives and every selected platform partition use this test profile automatically;
no partition or platform is excluded.

Compare runtime on the same machine and toolchain after building both variants with
`cargo test --workspace --no-run --locked`. Time the subsequent `cargo test --workspace --locked`
commands separately from compilation. To reproduce the unoptimized baseline without editing
the manifest, pass all five overrides to **both** the build and timed commands:

```sh
cargo test --workspace --locked \
  --config 'profile.test.package.beamcraft-geom.opt-level=0' \
  --config 'profile.test.package.beamcraft-model.opt-level=0' \
  --config 'profile.test.package.beamcraft-kernel.opt-level=0' \
  --config 'profile.test.package.steel.opt-level=0' \
  --config 'profile.test.package.openusd.opt-level=0'
```

## Optimized local builds and cold timings

For an optimized local build of both applications:

```sh
cargo build --release --locked -p beamcraft-cli -p beamcraft-ui -p beamcraft-usd-worker
```

The `release` profile keeps workspace code at optimization level 3, uses 16 codegen units and
disables LTO; third-party dependencies use optimization level 0 to reduce compile time. The
`dist` profile keeps application and dependency runtime code at optimization level 3, thin LTO
and one codegen unit for packaged builds; host build tools keep Cargo's defaults. Both profiles
use the same features and runtime source code. Use `--profile dist` to reproduce package
optimization locally; its executables are under `target/dist/` (or `target/<triple>/dist/` with
an explicit target).

Local dependency code prioritizes compile time over throughput; use `dist` for performance
measurements and distribution. Release runtime checks are unchanged; workspace engineering code
remains at level 3. Explicit workspace package overrides keep those crates at level 3 without
raising the optimization cost of Cargo's host build scripts or proc macros.

Measure compiler-cold builds with the helper, from a Bash shell on Linux, macOS or Windows:

```sh
bash tools/build-timings.sh --target aarch64-apple-darwin --output target/timings-after
# Optional comparison with package optimization:
bash tools/build-timings.sh --profile dist --target aarch64-apple-darwin --output target/timings-dist
```

Omit `--target` for the host target. Each output directory must be new. The helper uses an empty
target directory inside it and disables both Cargo compiler wrappers. It preserves `build.log`,
`metadata.txt`, the standalone `cargo-timing.html` report and build artifacts; it never clears the
normal target directory. Artifacts can occupy several GB. The registry download cache is reused,
and missing dependencies are downloaded during the timed command. Record whether downloads were
already cached when sharing a result. For a compile-only comparison, run `cargo fetch --locked`
first for both revisions and disclose that prefetch.

Compare before and after on the same machine, target, Rust toolchain, build-job count and registry
state, with no custom Cargo profile overrides or Rust flags. The helper records the revision,
working-tree status, platform, CPU, toolchain, command, exit status and elapsed seconds. Attach the
HTML and log when reporting timings; the HTML shows crate durations and the remaining critical
path. A Linux x86_64 measurement does not establish the goal in
[Apibim-com/BeamCraft#153](https://github.com/Apibim-com/BeamCraft/issues/153) of at most two minutes
on the reference Apple M5 for the `aarch64-apple-darwin` build. That acceptance requires the same
cold command on that machine, workspace tests, and opening the window against a demo store.

## Reusing dependencies

Ordinary Cargo commands reuse the local target directory. Give every worktree its own target
directory, which is the default (`target/` inside the worktree). Cargo locks a target directory
for the whole build, so worktrees sharing one through `CARGO_TARGET_DIR` wait for each other.
To reuse compiled dependencies across worktrees without that lock, use a compiler cache such as
`sccache` (below) instead of a shared target directory. Cargo separates profiles and target
triples inside one directory; artifacts for different target ABIs still need separate
compilation. If you do set `CARGO_TARGET_DIR`, unset it when following the packaging commands
below, which use the repository's `target/`.

An optional installed `sccache` can reuse dependency compilation after the target directory is
removed:

```sh
cargo install sccache --locked
RUSTC_WRAPPER=sccache cargo build --release --locked -p beamcraft-cli -p beamcraft-ui -p beamcraft-usd-worker
sccache --show-stats
```

In PowerShell, set `$env:RUSTC_WRAPPER = 'sccache'` for the build and remove it afterward.
No wrapper is required by the repository. Cache hits depend on the compiler, target and flags;
they help repeated builds and do not replace a genuinely cold benchmark. CI already uses
`Swatinem/rust-cache` for registry and target dependencies, with separate WASM and distribution-target
keys. The cache key hashes every `Cargo.toml` and `Cargo.lock`, so a pull request that changes a
manifest restores `master`'s cache only as a partial match. rust-cache then deletes every artifact
older than a week before the build, and the dependencies that rarely change, the GUI stack first,
rebuild (about 40 s on hosted macOS). Such a pull request saves its own cache on its first run, so
its later pushes match exactly; do not restrict saving to `master`.

The cold release CI jobs deliberately skip compiled caches and upload their timing HTML, log and
machine metadata as `build-timings-<triple>` artifacts. The Linux job runs on every pull request;
the macOS job runs on pushes to `master` and on manual runs, so it does not take a macOS runner
from the pull request's test shards. Downloads happen before the measured command. These artifacts
document compiler-cold builds on the hosted runners; reference-machine acceptance still needs the
Apple M5 run described above.

## Everything CI checks

CI (`.github/workflows/ci.yml`) runs on pull requests, pushes to `master` and manual dispatches.
A fresh local report chooses the two other operating systems for the quality lanes; the separate
platform track (`ci-platform.yml`) runs the whole workspace on all three operating systems on
every integration push, nightly and manual dispatch.
The first selected quality lane runs format/docs checks, with WASM, licences, fixtures and
boundaries retained. New commits/base snapshots need a new local report. The commands below
show the component checks; use the recorded runner for an eligible final result. nextest runs
no doctests: the `cargo nextest run --workspace` line is a full suite only together with the
`cargo test --workspace --doc` line after it, which the recorded gate runs as one unit. To run
the same checks locally:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
cargo test --workspace --doc
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo run -p beamcraft-boundaries -- check
cargo check --target wasm32-unknown-unknown $(cargo run -q -p beamcraft-boundaries -- portable)
cargo deny check
```

- **Module boundaries.** `beamcraft-boundaries check` compares the crates' dependencies with the
  table in [`contracts/f08-module-boundaries-v0.1.md`](contracts/f08-module-boundaries-v0.1.md); it also
  runs inside `cargo test --workspace`.
- **WASM.** `beamcraft-boundaries portable` prints the crates that must build for WASM
  (`-p beamcraft-geom -p beamcraft-model -p beamcraft-kernel`). In PowerShell, run it first and
  pass its output to `cargo check`; set `$env:RUSTDOCFLAGS = '-D warnings'` for the docs command.
- **Tools.** The WASM check needs `rustup target add wasm32-unknown-unknown`; the dependency check
  needs `cargo install cargo-deny --locked`. A check that could not run is not a passed check.
- **Offline.** Add `--offline --locked` to Cargo commands to work without downloads; never update
  `Cargo.lock` as a side effect.

The independent-reader gate runs in every `cargo test`: run
`cargo test -p beamcraft-cli --test cli -- independent_reader:: reference_reader:: --nocapture`.
The `beamcraft-usd-oracle` process re-reads the committed layer text with its own parser,
composition and vector algebra and cross-checks the closed forms; a failure fails the tests, and
no SDK or interpreter is needed. The exact contract case inventory, asserted fields and remaining
deviations are in [K1 acceptance evidence](design/k1-contract-acceptance.md).

## CI wall time and Windows runner queues

Recent successful runs in the [axisrow/BeamCraft fork](https://github.com/axisrow/BeamCraft/actions/workflows/ci.yml)
give the following wall times. The sample is every successful `ci.yml` run created between
2026-10-30T00:00Z and 2026-11-01T00:00Z, measured from `run_started_at` to `updated_at`
(sample taken 2026-10-31):

| Run | Successful runs | Median | Observed range |
| --- | --- | --- | --- |
| Full `master` CI (push): Linux, macOS, Windows and cold release builds | 16 | 6 min 24 s | 5 min 15 s–9 min 33 s |
| Pull request CI: Linux and macOS, without Windows or cold release builds | 59 of 62 | 5 min 30 s | 1 min 45 s–51 min 33 s |

Cancelled and failed runs are excluded. Three further successful PR runs (#604, #679, #680)
finished in 9–63 s — too short to include any real check — and are excluded from the PR row.
The slow tail is runner queueing, not work: on the evening of 2026-10-30, runs #636 (37 min)
and #639 (52 min) waited out a starved hosted-runner queue. These are observed fork timings,
not an upstream measurement or a guarantee for cold caches or busy runner queues. For examples,
see successful full runs [#661](https://github.com/axisrow/BeamCraft/actions/runs/41159116676)
and [#658](https://github.com/axisrow/BeamCraft/actions/runs/41158212875), and PR run
[#678](https://github.com/axisrow/BeamCraft/actions/runs/41169951787). Budget about 10 minutes
for a full run, plus any additional runner wait. The earlier 14–17 minute measurement from
2026-10-22 is historical. A green PR does not establish that the Windows checks pass.

Under the [recorded gate policy](plan/test-gate.md) a run covers the two operating systems
other than the locally verified one, so a run's wall time also depends on that pair and on
queue conditions. These are observations, not execution-budget thresholds: the recorded gate
enforces runner-only test budgets separately from compilation and queue wait.

Each job carries an explicit `timeout-minutes` (5–45 minutes depending on the job), so a hung job
fails sooner than GitHub's 6-hour per-job default. These limits bound execution, not runner wait.

Windows jobs queue for runners that the account shares across all of its repositories and
workflows, and hosted Windows runners are the scarcest standard tier: each Windows minute is
billed at twice the Linux rate, and plan concurrency counts Windows and macOS jobs against a
smaller allowance. During a burst — several pull requests, merges and retries at once — a Windows
job can sit in the queue for hours with no failure signal, because the run reads "queued", not
"failing". On 2026-10-21, run
[39648960935](https://github.com/Apibim-com/BeamCraft/actions/runs/39648960935) waited about
5 hours 40 minutes for a Windows runner while the rest of its jobs had long finished.

Two workflow-level guardrails bound our own contribution to such bursts; neither widens the
account quota:

- The `concurrency` group `ci-<ref>` with `cancel-in-progress` keeps at most one active CI run per
  branch or pull request; a new push cancels that ref's superseded run instead of queueing it.
- Per-job `timeout-minutes` fail fast when a job hangs after it starts. They do not bound queue
  time, and no workflow setting does: the 6-hour default is itself a per-job execution timeout
  that starts when a runner picks the job up. Run 39648960935 finished green after 6 hours
  4 minutes of wall time, queue included.

When CI looks stuck, first check whether the Windows job is queued rather than running, then look
for a burst across the account's Actions runs, cancel superseded runs and re-run the starved job
once the burst subsides.

The scheduled `CI runner queue alert` workflow checks queued jobs every 15 minutes, including
jobs waiting inside workflows that have already started. If any job has waited for at least 15
minutes, it opens one issue labelled `ci-queue` with the affected refs, jobs and run links. While
that issue remains open, later checks do not create duplicates. Close it after the queue drains; a
later incident then opens a new alert. The workflow uses the repository's `GITHUB_TOKEN` with
Actions read, Contents read (for checkout) and Issues write permissions.

## Releases

Owner policy (2026-10-27, [decision](plan/decisions.md#2026-10-27)): Windows x64 and ARM64
releases are built on the owner's computer and signed there with the company's signing identity.
Apple developer registration, Developer ID signing and notarization are scheduled after the MVP.
This records the intended release process; it does not add ARM64 or company-signing automation
to the workflow below. Existing macOS ad-hoc package signing remains unchanged.

Push a tag such as `v0.1.0`, or run `.github/workflows/release.yml` by hand. It builds unsigned
packages and attaches them to a GitHub release:

| Platform | Target | Package |
|----------|--------|---------|
| Windows | `x86_64-pc-windows-msvc` | `beamcraft-<tag>-x86_64-pc-windows-msvc.zip` |
| Linux | `x86_64-unknown-linux-gnu` | the same layout as a `tar.gz` |
| macOS | `aarch64-apple-darwin` | `BeamCraft.app` in a `tar.gz`, ad-hoc signed; Gatekeeper warns on a fresh download |

Every package holds `beamcraft`, `beamcraft-ui`, `beamcraft-usd-worker`, the Inter font
with its OFL-1.1 licence (in the .app under `Contents/Resources/`), the shipped libraries
of `assets/libraries/`, the environments of `environments/` (which carry the
DIN fastener set and the EN 10025 material grades) and the project documents.
The Linux desktop installer requires the UI and model worker. It installs the CLI when the
extracted directory includes it.
Build the package executables and package them:

```sh
cargo build --profile dist --locked --target <triple> -p beamcraft-cli -p beamcraft-ui -p beamcraft-usd-worker
bash packaging/package.sh <triple> <win|linux|macos> <tag>
```

The script uses the `dist` output; `packaging/Info.plist` is the .app template. CI extracts each
archive into a fresh directory and runs `beamcraft --version` from it.

Manual check on each OS: extract the package, run `beamcraft --version`, start `beamcraft-ui` and
confirm the window opens with text (without the font the window has no text).

Every platform uses one application icon: the official logo `docs/brand/beamcraft-logo.svg` on a
rounded tile, committed as `assets/icons/beamcraft-icon.png` (edge to edge, for Windows and
Linux), `beamcraft-icon-macos.png` and `BeamCraft.icns` (on Apple's grid), `beamcraft-windows.ico`,
its compiled resource `beamcraft-windows.res` (linked into `beamcraft-ui.exe` by the crate's
`build.rs` on MSVC targets, so no resource compiler is needed; the patched eframe sets it as
the window icon) and `beamcraft-linux-256.png`.
Release packaging needs no image tools; `assets/icons/README.md` describes the files. Release smoke
checks decode the packaged ICNS with `iconutil`. The grid raster ships as
`Contents/Resources/beamcraft-icon.png` in the macOS bundle and the edge-to-edge raster as
`assets/icons/beamcraft-icon.png` in the Windows/Linux archives: while `beamcraft-ui` runs, the Dock and taskbar show the process
icon, so the UI loads that file and applies it, falling back to the coded I-section when it is
missing. `cargo test -p beamcraft-cli --test macos_icon` checks the committed ICNS structure
without a Rust build of the UI or macOS. On macOS, also confirm the icon in Finder, the Dock and
the app switcher. The brand terms in `docs/brand/LICENSE-brand.txt` apply to the icon.

## Merge conflicts

**A pushed branch takes a moved `master` by a merge, never by a rebase.** When `master` moves
while a pull request is open, run `git merge origin/master` on the branch and push. A rebase
rewrites commits that are already published: it needs a force-push, and a branch stacked on this
one loses the base it was cut from. A conflict in a file that several commits touch is met again
at each of them, where a merge settles it once. The merged head is a new head: it needs a new run
of the recorded gate and a new receipt, as after any other push.

**A generated file is regenerated, never merged.**
[`apps/beamcraft-cli/COMMANDS.md`](../apps/beamcraft-cli/COMMANDS.md) is written by the command
registry, and its first lines name the command that writes it. When a merge of `master` or of
upstream conflicts there, take either side and run that command:

```sh
BEAMCRAFT_BLESS=1 cargo test -p beamcraft-cli --test cli registry::the_reference_is_current
```

`registry::the_reference_is_current` compares the file with what the registry produces and fails
the full recorded gate on any difference, so a conflict resolved by hand inside the file is at
best a slower way to the same text. The command builds the `cli` test target, so settle the other
conflicts of the merge first. Since 2026-11-17 the file was edited by hand in
eight merges on the fork's branches: six merges of upstream on sync and ancestry branches, and
two merges of `master` into working branches. `tools/fork-sync.sh` stops on such a conflict as on
any other; the rule is the same there.

## Fork and mirror maintenance

These steps are for maintainers of a fork or mirror, not for a contributor sending a change.

1. Keep the fork aligned with upstream: `bash tools/fork-sync.sh status` inspects the
   divergence, `bash tools/fork-sync.sh sync` merges `upstream/master`, gates it on the local
   recorded full gate and pushes `master`. A conflict on a fork-only path (the list:
   `tools/fork-stripes.txt`) keeps the fork
   version (including fork deletions); other files merge normally. Any other conflict aborts
   the merge and exits 2 with the file list: it needs manual integration in a separate branch,
   because auto-keeping the fork side would silently drop upstream work. After a green sync it
   lists the fork-only commits upstream does not have yet, with the exact commands for their
   upstream PR. Never land a sync merge through a squash-merged PR: the squash drops the merge
   ancestry, and every later sync re-merges a phantom upstream delta against a stale base.
   Upstream commits that touch `.github/workflows/` can only be pushed by the
   optional `FORK_SYNC_TOKEN` secret (a PAT with repo and workflow scopes):
   granting the default token the `workflows` permission makes GitHub reject
   the whole workflow file as invalid, so without the secret such a sync stops
   at the push (exit 4) until one is set. A PAT push also carries the account
   identity, so every synced master tip gets a CI run. The script doubles as the
   reference example for the small, single-purpose shell tools that live in [`tools/`](../tools/).
2. Mirror a merged fork PR to upstream: `bash tools/upstream-mirror.sh mirror <pr-number>`
   replays the PR's reviewed commits (the merge commit's second parent) on a fresh
   `upstream/master` and opens a mirror PR in `Apibim-com/BeamCraft` whose head is the replay
   branch. Commits already upstream drop out as empty cherry-picks; a PR touching only
   fork-only paths (the list: `tools/fork-stripes.txt`) is skipped, and the stripe paths of a
   mixed PR are stripped from the replay; any other conflict
   stops the run for manual resolution — the mirror never auto-merges. `bash
   tools/upstream-mirror.sh delta` prints the batch candidate: the diff of the two masters
   minus the stripe paths. The same workflow runs
   automatically when a PR merges into fork `master` and on `workflow_dispatch` with a PR
   number. Direct pushes to fork `master` bypass the PR trigger: mirror those by hand.
3. Gate a branch before it becomes an upstream PR: `bash tools/upstream-pr-gate.sh <head-branch>`
   fails when the branch is based on a stale `upstream/master` (it prints how many upstream commits
   are missed) or when its diff deletes files that exist in `upstream/master` — rerun with
   `--allow-delete <path> ...` listing every path meant to be deleted. On success it prints a short
   diff summary. The script is read-only: it checks and never pushes, merges or rewrites anything.

Mirrors (forks) of this repository keep their own `master` aligned with this one. This
repository ships only [`tools/sync.schema.example`](../tools/sync.schema.example) — the schema
of such a sync, given as an example. No runnable sync script is committed here: upstream has
no write access to any mirror, so sync automation cannot run from here. Keep your script
inside your mirror and hold it to the schema: merge upstream commits without rewriting them,
stop on a conflict for a human decision, and run the full recorded gate (`CONTRIBUTING.md` step 3) before committing
the merge.
