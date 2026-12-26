# Memory pressure

Load is what a waiter sees; memory is what kills a run. Every recorded budget death on the
shared machine ran with the compressor holding 6–11 GB
([issue #870](https://github.com/axisrow/BeamCraft/issues/870),
[issue #876](https://github.com/axisrow/BeamCraft/issues/876)). Admission samples the load
averages, the compressor and the swap, and a failed run is named for what killed it.

- **The probe.** The queue's three probes 30 s apart ([Gate queue](queue.md)) are calm only
  when `load1 < 8`, `load5 < 10`, the compressor is below its ceiling **and** swap in use is
  below its ceiling. A hot reading of any of them resets the streak; the gate keeps its place,
  and the log names every ceiling the reading crossed:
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
  below interactive priority ("Load on a shared machine" in the [README](README.md)): an admitted
  gate shares the CPU with foreground apps instead of starving them. On a quiet machine — a
  dedicated build box, a night schedule — an operator tightens the band back down in
  `BEAMCRAFT_GATE_ADMISSION`.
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
