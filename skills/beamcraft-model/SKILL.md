---
name: model
description: Drive BeamCraft steel detailing through the beamcraft-cli - create, update and inspect members and plates (define-profile, define-material, create-member, create-plate, update-element, inspect-elements), derive the dimensions a source does not show (calc) and record them (record-create), check the model and its calculations (check-model, check-calculations), create and verify a store (create-project, open-revision), pick and resolve coordinates (pick, list-feature, lookup-feature, snap), and snapshot or export views (snapshot-view, export-view). Use when the user asks to model, edit, move or list elements in a BeamCraft store, to compute a dimension from a drawing or a standard, to check a model against its recorded requirements or a store, to snap or resolve a coordinate or feature address, or for a view snapshot or export. The slash command /beamcraft:open launches the native viewport app separately.
argument-hint: [what to do, and where]
---

# Drive BeamCraft through the CLI

One entry point for every BeamCraft task: model members and plates, derive and record the
dimensions a source does not show, check the model and its calculations, create and verify a
store, pick and resolve features, snapshot and export views. Wrap only the `beamcraft` binary.
There is no MCP server and no daemon: the CLI is the single contract, and every reference
below embeds real captured output from it as acceptance evidence.

## Build the binary

The plugin ships no binary. Build the CLI once from a BeamCraft checkout; every example calls it
as `beamcraft`.

```sh
cd <beamcraft-checkout>
cargo build --offline -p beamcraft-cli --bins
<beamcraft-checkout>/target/debug/beamcraft --version
```

## House rules

- **Units.** Millimetres and radians, right-handed, Z up. Never convert inside a CLI argument.
- **Real runs only.** Run the real binary for every step and quote the JSON you captured. Never
  invent, paraphrase or simulate output. "It works" means you captured the JSON.
- **Derive, never assume.** A dimension the source does not show is the start of a calculation,
  not a guess. Compute it with `beamcraft calc --rule ID --input NAME=VALUE ...` and quote the
  reply's `basis` and `results`; `calc` with no `--rule` lists the pinned rules. A rule that is
  not pinned, or a value the standard leaves to the design calculation, is refused with what is
  missing named: report that as a missing basis, never as permission to assume.
- **Record what you derive, then check.** A derived value the model must meet is a requirement
  only once it is recorded: `record-create --kind derived_requirement` takes the same rule and
  inputs, the result and the value `calc` gave, and refuses a value that is not the rule's own.
  Give `--tolerance-mm` above 0.25 mm. Finish every modelling task with `check-model` (the model
  against its records, and its clashes) and `check-calculations` (every recorded derivation
  recomputed and judged): a red or unknown reply is a result to report with its findings, never
  a refusal to retry. `reference/calc.md` carries one captured run.
- **Never crashes.** The CLI does not panic on input. Every refusal is one JSON object with a
  stable `code` and `message` and exit code 2; treat it as the normal error channel and read it.
- **`--op-id` on every write.** Repeat the same id on a retry: the same id with the same
  arguments replays; the same id with different arguments is refused (`OP_ID_REUSE`). A
  `create-*` without `--new-id` derives the new id from `--op-id`, so the verbatim retry of an
  exit 4 or 124 replays without knowing the id it never saw.
- **Exit codes.** 0 success, 2 input or validation refusal, 3 backend unavailable,
  4 outcome unknown, 124 deadline, 130 cancelled.
- **Deadlines.** Every command that reads or writes the model takes `--timeout-ms MS` and
  `--cancel-after-ms MS` (1..120000 and 0..120000). `--timeout-ms` is the budget of each
  layer-engine operation of the command, 60000 by default. A reply with code `CANCELLED` and a
  message that names a deadline means the store outgrew that budget; nothing was written.
  Rerun the same command with the same `--op-id` and `--timeout-ms 120000`. When the message
  says the option is at its maximum, a larger budget cannot help: build a smaller store or
  wait for the per-element cost fix.
- **Approved tasks.** Resolve the repository task and its approved requirements before
  preparing commands. The launcher supplies `BEAMCRAFT_TASK_SPEC` and
  `BEAMCRAFT_TASK_SPEC_SHA256` in every BeamCraft call for the task. For final screenshot
  delivery the launcher runs `beamcraft run-script --store ROOT --file COMMANDS.json
  --task-screenshot FILE.png`. Deliver the PNG with its `checks` only after exit 0 and a
  `task_screenshot` of `screenshot_saved`. Capture stdout and stderr, including
  `task_checks` pages, so the builder can act on red findings or resolve missing approval.

## References - follow the one the task needs

- `reference/store.md` - `create-project`, `open-revision`, `inspect-elements`: create a store,
  verify its integrity, list what it holds.
- `reference/model.md` - `define-profile`, `define-material`, `create-member`, `create-plate`,
  `update-element`, `import-elements`: publish definitions, model or edit elements, author
  many elements from one document.
- `reference/calc.md` - `calc`, `record-create --kind derived_requirement`, `record-list`,
  `check-model`, `check-calculations`: derive a dimension, record it, and check the model and
  its calculations.
- `reference/pick.md` - `pick`, `list-feature`, `lookup-feature`, `snap`: resolve coordinates,
  feature addresses and snaps.
- `reference/view.md` - `snapshot-view`, `export-view`: snapshot a scene, export a view bundle,
  open the native viewport.

## Apply it to the request

1. Build the `beamcraft` binary if it is not built (the command is above).
2. Ensure a store exists - `reference/store.md` shows `create-project` - and read the reference
   file for the task.
3. Run the real binary for every step; quote only captured JSON as evidence, and prove a write
   by inspecting afterwards (element ids, the new revision `sequence`, quantities).
4. Record every dimension you derived, then run `check-model` and `check-calculations` and quote
   their `status` and findings.
