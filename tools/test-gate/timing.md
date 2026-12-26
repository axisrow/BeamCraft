# Comparing two recorded runs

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
