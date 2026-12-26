# Gate queue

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
  and macOS: three probes 30 s apart under the load and memory ceilings of
  [Memory pressure](admission.md). Windows skips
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
