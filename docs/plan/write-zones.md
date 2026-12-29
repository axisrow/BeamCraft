# Write zones

A zone is a directory and a domain name. The private paths of two zones never overlap, so pull
requests that stay in two different zones bring no textual conflict into a merge of `master`.
This note is the zone map of the tree. It comes from the structure plan for parallel work
([axisrow/BeamCraft#737](https://github.com/axisrow/BeamCraft/issues/737), measures B2, B3 and E4)
and records no owner decision: the decisions stay in [decisions.md](decisions.md), and nothing
enforces the map yet (see "What reads the map").

## Two rules

1. **A new module goes into its domain's directory or takes its domain's name.** Drawing is the
   pattern: `crates/commands/src/drawing.rs` with `drawing/`,
   `crates/commands/src/worker/drawing.rs`, `crates/engine/src/drawing/`,
   `apps/beamcraft-cli/src/drawing_cmd.rs`, `apps/beamcraft-cli/src/help/drawing.rs`,
   `apps/beamcraft-cli/tests/drawing_*.rs`, `apps/beamcraft-cli/tests/pick/drawing/` and
   `apps/beamcraft-ui/src/drawing.rs` are the drawing files, each named after its domain or
   inside its domain's directory. A module of a new domain takes the domain's name in every
   place it needs. A module of an existing domain joins the domain's directory. Neither is
   added to a file named by kind.
2. **A file named by kind rather than by domain is a hub.** `app.rs`, `library.rs` and `check.rs`
   say what a file is, not what it is about, so every domain appends to it, and two pull requests
   meet where the file ends. A hub is split by domain once it passes about 2,500 lines of code,
   counted outside its `#[cfg(test)]` modules. A registry (the last row of the map) is not a
   hub: it is appended to by construction.

   On 2026-12-26 three kind-named files were over the mark: `crates/steel/src/model/command.rs`
   (5,409 lines of code), `apps/beamcraft-ui/src/app.rs` (5,026) and
   `crates/steel/src/engine/check.rs` (2,843). `crates/commands/src/library.rs` was under it, at
   2,095 lines of code beside 9,385 lines of inline tests.

## The zone map

| Zone | Private paths | Writers at once |
|---|---|---|
| core | `crates/geom`, `crates/model`, `crates/json`, `crates/kernel` | one per crate |
| platform | `crates/engine`, `crates/host`, `crates/session`, `crates/ifc` | one per crate |
| store format | `crates/layer-engine` | one |
| steel | `crates/steel/src/{model,kernel,engine,layer}/` | one per sub-layer |
| commands | `crates/commands/src/<domain>*` | one per domain |
| cli | `apps/beamcraft-cli/src/<domain>*`, `apps/beamcraft-cli/src/help/<domain>.rs`, `apps/beamcraft-cli/tests/<domain>*` | one per domain |
| ui | `apps/beamcraft-ui/src/<domain>*`, `apps/beamcraft-ui/src/app.rs`, `apps/beamcraft-ui/src/app/<panel>.rs`, `apps/beamcraft-ui/tests/<area>.rs` | one per module |
| environments | `environments/<region>/`, `apps/beamcraft-cli/tests/<region>_*.rs`, `docs/design/<region>-*.md` | one per region |
| worker protocol | `crates/commands/src/worker*`; `apps/beamcraft-cli/src/{report,command_context,session_cmd,script_cmd,view,view_export,view_screenshot}.rs`; `apps/beamcraft-ui/src/command.rs` | one |
| gate and CI | `tools/test-gate`, `tools/*.sh`, `.github/workflows/` | one |
| contracts and notes | `docs/contracts/<id>*.md`, `docs/design/<task>.md` | one per document |
| registries | `registry.rs`, `apps/beamcraft-cli/COMMANDS.md`, `ATTRIBUTION.md`, the module lists, `Cargo.lock` | append only |

A writer is an open pull request that changes a path of the zone. A word in angle brackets
stands for one path segment: a domain, a panel, an area of the UI tests, a region, the ID of a
contract, the ID of a task. A star after it names every entry of that directory, whatever its
name and whether it is a file or a directory. A kind-named entry is a hub of rule 2: it counts
as one and has one writer until it is split. A region is a directory of `environments/`; a test
name writes its hyphens as underscores.

The module lists of the last row are the files that only list their modules, one line per file:
the `lib.rs` of a crate without code of its own (`crates/commands/src/lib.rs`), the `mod.rs` of
a split module (`crates/steel/src/engine/mod.rs`) and the root file of a test binary
(`apps/beamcraft-cli/tests/cli.rs`) with its one guard test. A file that carries code after its
list is not one of them: `apps/beamcraft-ui/src/app.rs` lists the panels and belongs to `ui`.

Where two rows name one path, the narrower row wins: the worker protocol and the registries
over every other row, and `environments` over `cli` and `contracts and notes`. A path that no
row names belongs to no zone and is written by one pull request at a time. Among them: the
manifests and lint settings of the workspace, the root documents, `docs/README.md`,
`docs/architecture.md`, `docs/development.md`, this directory, the evidence documents under
`docs/`, the assets, the licences, the packaging, `.github/` outside its workflows, the fixture
data and tools, `skills/`, `apps/boundaries`, `apps/beamcraft-usd-worker`, and what the rows of
`steel`, `commands`, `cli` and `ui` leave out of those four trees: their manifest, licence and
README, the examples and `tests/` of `crates/steel`, `apps/beamcraft-ui/build.rs` and
`apps/beamcraft-ui/tests/support/`.

## The lower layers are a platform lane

A pull request that writes in `core`, `platform`, the `store format` or the `worker protocol` is
cross-zone, whatever its issue says: those zones underlie every other zone, so a change in one of
them can reach every zone that builds on it. The orchestrator runs one such pull request at a
time in each crate of `core` and `platform`, and one at all in the `store format` and the
`worker protocol`, as the last column of the map says, and lands a lower-layer pull request
before the feature pull requests that depend on it.

The P0 item of the structure plan on `SCHEMA_DESCRIPTOR` needs no work here. The text of the
authored descriptor is spelled once, in
[`crates/layer-engine/src/authored.rs`](../../crates/layer-engine/src/authored.rs); the 0.2
additions of `authored/coordination.rs` compose it by reference, the views descriptor of
`authored/views.rs` and the three drawing descriptors of `crates/commands/src/drawing/` are
constants of their own, and the tests read the constants instead of embedding their values.

## What reads the map

The recorded gate's path classifier is the first place the map is code. `zone` in
[`tools/test-gate/src/report.rs`](../../tools/test-gate/src/report.rs) derives a zone from a path
by the patterns of this table, by the legend above, and is the one place that does. The table is
held there row for row and pattern for pattern, and a test of the gate pins it to this note, so
the two change together, in the `gate and CI` zone. Three items need the tree and not the path,
so `zone` does not derive them: `apps/beamcraft-cli/tests/<region>_*.rs` and
`docs/design/<region>-*.md`, whose region is a directory of `environments/`, and the module
lists, which are found by content. Such a path keeps the zone of the row that names it by path,
and has none when no row does.

A zone is not a gate scope. The classifier, `selection` in the same file, derives the scope of a
receipt from the paths of a diff: it knows two application zones, lists 33 UI-local files by hand
and sends every path outside them to `full`, reading ordinary Markdown as no change. It takes one
list from the map, the CLI files of the worker protocol row; its other lists are the gate's own
and stay.

The last column is a scheduling input: at most that many open pull requests write in a zone at
once. Before a worker starts, [`tools/pr-overlap.sh`](../../tools/pr-overlap.sh) names the open
pull requests that write in the planned write set.

## Zone labels

A pull request that writes in a zone carries that zone's label: `zone/`, then the zone's name in
lower case with the spaces as hyphens, `zone/gate-and-ci` for `gate and CI`; one that writes in
several zones carries one label per zone. A pull request whose paths no row names carries no
zone label, and `tools/pr-overlap.sh` stays the check on its write set, including when an open
pull request carries no label. The worker adds the labels when it opens the pull request, as it
adds `in progress` to the issue it works on. The Agent Orchestrator opens no second pull
request under a zone label that an open pull request already carries, unless the zone's column
in the map above allows more writers at once and the two write sets share no path; dependent
work is stacked on the open pull request or waits for its landing. The columns that allow a
second writer are those of the form "one per crate, domain, module, document, region or
sub-layer", and `append only` for appends to different entries; the bare `one` allows no
second pull request.
