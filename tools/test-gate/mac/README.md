# Cloud-first builds and the shared Mac

The pilot is opt-in. A checkout alone changes no accounts, startup files, credentials,
GitHub settings or required checks. Keep owner approval and merge rights separate from
cloud review. Use trusted code for every installation step.

## Measure first

Follow [Comparing full runs](../README.md#comparing-full-runs) on the 10-core, 24 GiB
Mac with the dispatcher off and identical limits of two compiler jobs and six nextest
slots. Run the two series separately. Keep Activity Monitor open. Compare foreground
responsiveness with the wake-up delays, pressure levels, swap and compressor peaks and
active times saved for each trial. Repeat on the managed setup before rollout.
The target is a warm median of 300 seconds, all baseline tests, zero new ignores, zero
JUnit skips and the same outcomes. A missing result, a timeout or a stopped process is
never evidence of a speedup. Keep the existing budgets even if the target is missed.

## Pilot the cloud

1. Land the trusted publisher on the default branch. Confirm the repository permits
   Actions artifact downloads and the publisher's narrowly scoped PR write permission.
   Check the [manual workflow](../README.md#hosted-linux-gate) on a current, trusted PR.
2. After measurement, set the Actions repository variable `BEAMCRAFT_CLOUD_GATE` to
   `true`. Open a PR and push a second head. Verify the full gate starts automatically
   on each new head, superseded work stops, and the final verdict and published receipt
   match the latest base and head. Check the original JUnit and test inventory. Confirm
   that a failed gate leaves no matching green receipt.
3. Enable **Code review** for the connected repository in
   [Codex settings](https://developers.openai.com/codex/integrations/github/).
   Select **Automatic review** for the repository and check the personal review
   preference where applicable. Verify a review on the current diff before removing
   local reviewers. Keep independent review and the owner's explicit merge decision.
4. To roll back, unset the variable and use the local receipt flow. Keep updates to
   required checks and gate policy separate from the pilot.

## Share one Mac slot

Use Apple silicon, an APFS system volume, macOS 13 or later, the Xcode command line
tools, Rust 1.99.1 with Clippy and rustfmt, and cargo-nextest 0.9.149. Drain active
jobs first. Under each account remove any old `mac-recheck` LaunchAgent using
[its uninstall command](../README.md#legacy-nightly-mac-recheck-for-axisrowbeamcraft).
Use the following commands at the repository root as the owner.

```sh
bash tools/test-gate/mac/setup.sh build
sudo bash tools/test-gate/mac/setup.sh install "$USER"
bash tools/test-gate/mac/setup.sh status
bash tools/test-gate/mac/terminal.sh install
. "$HOME/.local/share/beamcraft-dispatch/path.sh"
bash tools/test-gate/mac/terminal.sh status
```

Pass additional local user names to `install` as needed. Group membership may require
a new login. Run the per-terminal installation once under each participating account.
It adds an idempotent hook for zsh and Bash. Check `command -v cargo` in a new terminal.
It should resolve to `~/.local/share/beamcraft-dispatch/bin/cargo`. Ordinary project
builds, tests, nextest, Clippy and `cargo run` enter the system queue, including other
worktrees and explicit manifest paths. Unrelated projects keep their existing Cargo.
Direct gate commands find the installed dispatcher through the system marker. If it is
unreachable, wait for the service to recover before retrying.

The non-login `_beamcraftdispatch` launchd service admits one eligible request at a
time through a local group socket. It identifies the connecting user with the macOS
`getpeereid` call. The dedicated agent account always waits for idle conditions,
even when requesting terminal privileges. No client command or PID goes to the broker.
A kernel file lock protects a surviving build during service restart. Each client launches
its own work at utility QoS. Native builds get up to two compiler jobs.
Nextest gets up to six slots. [Tests that start concurrent CLI workers](../README.md#load-on-a-shared-machine)
reserve multiple slots. Plain `cargo test` uses libtest, which has no such weights,
so it gets up to two test threads. These limits leave headroom on the reference Mac.
They cannot bound the number of threads a single test or a linker creates internally.
Smaller positive environment limits are preserved. For a full gate the dispatcher also
applies a lower `NEXTEST_TEST_THREADS` to the gate's explicit `-j` argument.
Interactive programs keep their standard input and settings. Managed builds and tests
have private settings and temporary files. The client allocates a fresh directory
for each invocation and removes it on exit, including after a failed command.
Test artifacts default to no debug symbols and retain debug
assertions and overflow checks. Each account keeps its own tools, caches and credentials.
Identical clean managed full gates can reuse the previous per-user verified report
under the lock. A new SHA, different base, environment or tools, local Cargo config,
missing evidence, or explicit `--report` requires a fresh check.

Admission needs normal macOS memory pressure, compressor below 10 GiB, swap below
13.5 GiB and one/five minute load below 8/10. The owner's terminal can work during input.
Idle work additionally requires AC and 900 seconds without input. The broker probes once
per second while busy. Missing memory readings, pressure, loss of a heartbeat or an idle
task losing its conditions revoke the grant. The client terminates only its supervised
process tree. Revocation returns `INCOMPLETE` (75), Ctrl-C returns 130 and ordinary
command failures retain their status. The per-user queue, when requested, stays inside
the system slot. `setup.sh status` shows the shared queue, current health and last fallback.

## Migrate agents gradually

```sh
sudo bash tools/test-gate/mac/agents.sh create
sudo bash tools/test-gate/mac/agents.sh audit
```

The first command provisions a new standard `beamcraft-agent` login, prompts for a local
password, denies that account traversal of the owner's home and clones the public project
over HTTPS. Existing accounts keep their rights. It refuses to adopt a pre-existing
account. Use a separate login session, a clean toolchain and a dedicated, minimally scoped
identity if write access is needed. Never copy or forward SSH keys or sockets, Git signing
configuration, keychains, personal folders, access tokens, or owner worktrees. Check
any additional personal data on shared volumes separately. Move one agent at a time,
verify its workflow, and stop the equivalent owner-session agent. Commands submitted
from the dedicated account use idle admission.

A terminal hook coordinates cooperative callers. An unrestricted local shell can still
start a tool directly. The transition keeps that access until the cloud pilot is proven.
For the final no-bypass check, end **all** agent sessions on the human account, remove
their host launch and remote-shell access and migrate agents to cloud-only execution.
After logging out the dedicated account, explicitly retire it.

```sh
sudo bash tools/test-gate/mac/agents.sh retire-after-cloud
```

This refuses a busy account, disables the dedicated login, removes its dispatcher
membership and retains its files. Verify agents have no host command channel, shared
owner session, access to the daemon or ability to launch a native compile at that point.

## Idle fallback

The optional poller serves `axisrow/BeamCraft`. It never registers the Mac as a GitHub
runner. Only a queued first attempt of the fork's own open PR in `ci.yml` is eligible.
The poller stores the exact head/base and stages a public Git bundle from a bare mirror.
It waits for 15 minutes of observed cloud queue time, or a GitHub outage with a previously
staged request last confirmed less than an hour ago. It needs the idle slot even to fetch
source. A missing snapshot during an outage waits for connectivity. Access denials,
malformed responses and a closed or superseded PR invalidate the request. Cloud ownership is
checked again at admission and polled during execution. When GitHub starts or supersedes
the run the diagnostic stops. A network partition can hide a cloud start. The local
result stays diagnostic and cannot satisfy or overwrite GitHub checks.

1. Prepare a separate macOS guest on the same host with Apple's
   [Virtualization sample](https://developer.apple.com/documentation/virtualization/running-macos-in-a-virtual-machine-on-apple-silicon).
   Use a disposable standard user named `beamcraft`, no personal data, iCloud, SSH,
   signing identities, forwarded credentials or automatic login. Install Xcode command
   line tools and the pinned Rust tools. Use a trusted checkout outside `~/source`
   and fetch all locked dependencies as `beamcraft`. Prewarm the same target path.
2. Inside the image, install the trusted executable and worker. Example commands from
   its trusted checkout follow. Use administrator privileges only for file installation.
   The worker itself runs as `beamcraft`.

```sh
rustup toolchain install 1.99.1 --component clippy,rustfmt
cargo +1.99.1 install cargo-nextest --version 0.9.149 --locked
cargo +1.99.1 fetch --locked
cargo +1.99.1 build --locked -p beamcraft-test-gate
export CARGO_TARGET_DIR="$HOME/gate-target" CARGO_BUILD_JOBS=2 BEAMCRAFT_GATE_MAX_JOBS=4
export BEAMCRAFT_CONFIG_DIR="$(mktemp -d)" RUSTUP_TOOLCHAIN=1.99.1
target/debug/beamcraft-test-gate check --scope full --base HEAD
sudo install -d -o root -g wheel -m 755 /usr/local/libexec
sudo install -o root -g wheel -m 755 target/debug/beamcraft-test-gate /usr/local/libexec/
sudo install -o root -g wheel -m 755 tools/test-gate/mac/guest.sh /usr/local/libexec/beamcraft-guest.sh
sudo install -o root -g wheel -m 644 tools/test-gate/mac/guest.plist /Library/LaunchDaemons/com.github.axisrow.beamcraft.guest.plist
```

3. Ensure `~/source` and `~/evidence` are absent. Verify that the guest can boot to the
   worker without an interactive login or unlock. Shut the scrubbed guest down fully.
   Use the bundle containing `Disk.img`, `AuxiliaryStorage`, `HardwareModel` and
   `MachineIdentifier`. On the host, prepare a private mode-600 file containing one
   `Authorization: Bearer TOKEN` header. Use a dedicated read-only GitHub credential
   scoped to Actions, pull requests and contents for this repository. Keep it outside
   the repository, agent home and guest. Do not put its contents on the command line.
4. Enable the poller only after the cloud workflow and Mac acceptance checks are ready.

```sh
sudo bash tools/test-gate/mac/setup.sh enable-fallback "$VM_BUNDLE" "$HEADER_FILE"
bash tools/test-gate/mac/setup.sh status
```

Each job gets a 4-vCPU, 8-GiB VM, a disposable APFS clone, a read-only input directory
and a private output directory. The guest runs at most two compiler jobs and four nextest
slots. Networking is off. Checkout and execution of PR code happen inside the guest.
Missing offline dependencies require a refreshed trusted template.
Drain existing work and repeat `enable-fallback` to replace the template or credential.
Results are stored by head and base under
`/Library/Application Support/BeamCraft/Dispatcher/fallback`. Inspect `result`, `job.json`
and `output` as an administrator. A failure, cancellation or incomplete attempt is retained
without automatic retries. A local PASS requires the pinned toolchain and matching full
inventory, JUnit, report, PR tree and job limit. Treat guest output as untrusted data.

## Mac acceptance and rollback

- From two worktrees in different accounts queue a build and a full gate. Observe one
  active slot with `setup.sh status`. Check the owner's editor and terminal while they run.
  A second managed process must wait, including across a service restart. Confirm the
  terminal hook leaves an unrelated Cargo checkout alone.
- Verify that a queued fallback stays off during keyboard use, battery operation,
  missing readings, memory pressure and a live owner job. On AC and idle, observe one
  disposable VM. Return to the keyboard, unplug or stop the broker. Check within five
  seconds that the owned job stopped, unrelated processes survived and no PASS appeared.
  Inspect guest isolation and compare the actual inventory with a trusted Mac run.
- Confirm a completed, failed, cancelled or superseded cloud run starts no fallback.
  Check a queued snapshot during a simulated API outage. Never merge from a local
  diagnostic or silently retry an interrupted run.
- Once the cloud path is reliable, retire agent logins and disable fallback. To remove
  the pilot, drain jobs, run `terminal.sh uninstall` per operator and then uninstall the
  system service. The scripts retain accounts, evidence, template and the lock inode.

```sh
sudo bash tools/test-gate/mac/setup.sh disable-fallback
bash tools/test-gate/mac/terminal.sh uninstall
sudo bash tools/test-gate/mac/setup.sh uninstall
```
