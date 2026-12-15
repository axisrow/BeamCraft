# E04: IFC reference conversion study — the minimum input contract

Date: 2026-11-05. Status: **input-side slice delivered (2026-11-05), the shapes reader
(2026-11-12) reads the placed geometry, and the first conversion slice (2026-12-15) converts
one IFC4 delivery into one read-only USD reference layer with its loaded/skipped report**
(`beamcraft ifc-convert`); the stored-reference workflow beyond the current admission profile,
refresh and assignments are not implemented and remain owner-tracked in
[Apibim-com/BeamCraft#527](https://github.com/Apibim-com/BeamCraft/issues/527).

The owner requires a read-only IFC reference workflow in the MVP (decision of 2026-10-27) and
separately a native editable steel IFC import. This slice serves only the first: it never makes
a reference editable, never builds native elements, and leaves item import (I01–I03) untouched.
The workflow contract is
[`docs/contracts/f12-external-reference-workflow-v0.1.md`](../contracts/f12-external-reference-workflow-v0.1.md);
XR-SOURCE-002 pins the conversion record facts, and this slice delivers the *input* half of
those facts — what any future converter consumes and is audited against.

## The shapes reader (2026-11-12)

After the inventory came the geometry: `beamcraft_ifc::shapes::read` reads the *placed triangle
bodies* of the same bytes, and `beamcraft ifc-shapes --source FILE` reports them headlessly.

| Piece | Where | What |
|---|---|---|
| Shapes reader | `beamcraft_ifc::shapes` | every product whose seventh attribute resolves to an `IfcProductDefinitionShape`, its `IfcLocalPlacement` chain, its `IfcTriangulatedFaceSet` bodies, the declared length unit; bodies leave the reader in millimetres, every unreadable construct is an explicit loss, and the budgets (instances, vertices, triangles, listed bodies) are module constants |
| Shapes command | `ifc-shapes` (family `ifc`, route `Ifc`, access `read`) | one JSON object: the source digest and size, the declared schema, the length unit, product and shape counts, per-body identity, vertex/triangle counts and placed bounds, the loss list |
| Display bundle | `export-view --source FILE` | each read body becomes one engine reference-kind display element (`engine::scene::foreign_display_element`, the kernel `TriMesh` rules); the snapshot is pinned to the file's own SHA-256, so the same bytes give the same bundle and `from_bundle` re-validates it like a store snapshot; the framed store extras and the colour-set evaluation are refused — a source file is one read-only display |
| Source screenshot | `screenshot-view --source FILE` | the same relay as `--store`, handing `--source` to `beamcraft-ui`, which exports the bundle from the CLI and renders it; no store is opened; `--store` given a file now refuses with "a file and not a store" (the display issue's minimal ask) |
| Native window | `beamcraft-ui --source FILE` (no `--screenshot`) | the window opens on the same bundle, read-only: orbit/fit/pick with no store, the file watched for its own changes (a change is said and re-read, never mixed), every writing bench, undo/redo, publish and store query gated off, the header naming the file with the Read-only state; a click picks in this process and the properties panel shows what `ifc-shapes` reports for that body (entity, GlobalId, name, placed bounds), keyed by the display ids the engine derives (`engine::scene::foreign_display_id`), so facts read from other bytes than the snapshot's pin are refused; `Open IFC…` in the export panel, the start page's file picker and the menu's Open entry (issue 617) open a file into the same window |

Placement frames follow `IfcAxis2Placement3D`: Z from `Axis` (default 0,0,1), X from
`RefDirection` orthogonalized against Z (default 1,0,0), Y = Z x X. A file without a usable SI
length unit counts its products but reads no body (`GEOMETRY_WITHOUT_LENGTH_UNIT`): the
millimetre contract cannot be honoured, and conversion-based factors stay uninterpreted, as in
the study scan. The committed fixture `tests/fixtures/ifc/plate-hole.ifc` — the 120 x 80 x 10
plate with one 18 mm hole at (60, 40) of the display issue plus a second plate — pins the exact
facts, and the writer round trip asserts the same numbers against a fresh `export-ifc` output.

What this reader deliberately is not: no schema table (products are recognised by their
attribute shape resolving to an `IfcProductDefinitionShape`, not by a name list), no conversion
into a stored USD reference, no native elements, no identity matching across deliveries, and no
claim about which entity families a converter must admit — those remain the owner decisions the
study records upstream.

## The first conversion slice (2026-12-15)

The owner decisions of 2026-12-12 (recorded upstream through PR #956) answer the open
questions: the MVP reference workflow supports **IFC4**, the admitted converter is the Rust
**IFClite** exporter (`ifc-lite-export` 33.0.0 with its three required packages
`ifc-lite-core`, `ifc-lite-geometry`, `ifc-lite-processing`, each exactly 33.0.0) under the
approved **MPL-2.0 exception**, the input IFC and the converted USD reference are each capped
at **500 MiB** (524,288,000 bytes, measured separately), and the workflow keeps **one
read-only reference and a report of the loaded and skipped content**. The licence text,
provenance (upstream commit `ad49ff8642c1193f70b7fe87448de6afe6ded2a3`, verified archive
checksums) and the exact `deny.toml` exceptions are in `ATTRIBUTION.md` and `AGENTS.md` §5;
every other new package the graph pulls in is MIT/Apache-2.0/BSD/ISC/Zlib/0BSD/CC0-class and
passes the unchanged global allowlist.

```text
beamcraft ifc-convert --source FILE --output FILE [--overwrite true|false]
```

| Piece | Where | What |
|---|---|---|
| Conversion | `beamcraft_ifc::convert` | `convert(bytes) -> Conversion`: the bounded scanner re-reads the input under the 500 MiB cap (framing, schema, inventory, losses), refuses a declared schema outside IFC4, hands the bytes to `ifc_lite_export::export_usd`, caps the emitted layer, scans it with bounded budgets and computes the skipped classes |
| Command | `ifc-convert` (family `ifc`, route `Ifc`, access `write`) | writes the layer to `--output` (staged, `--overwrite` to replace) and prints one JSON report; refusals are exit 2 |
| Report | `output.conversion_json` | the input facts (the whole `ifc-inspect` reply minus its outcome), the loaded side (layer bytes, prim/mesh/material/xform counts, prim counts per `ifc:class`, `ifc:GlobalId` count) and the skipped side (input entity classes with no prim of that class, capped, with a truncation flag) |

Facts the layer and report pin:

- **The gate runs before the converter.** The exporter answers a bare "no render geometry"
  even for bytes that are not a STEP file, so our own framing and schema reading refuses
  first: not-a-STEP-file and non-IFC4 declarations never reach it, and a readable file with
  no renderable geometry is an explicit refusal (`NO_RENDER_GEOMETRY` diagnosis).
- **The converted layer is self-contained USDA**: `#usda 1.0`, `defaultPrim = "World"`,
  `metersPerUnit = 1`, `upAxis = "Z"` — metres in IFC's own Z-up frame, no basis conversion.
  A wrapper reads it at millimetre scale through the explicit units correction of the
  reference workflow (`correct-reference-units --meters-per-unit 1 --up-axis Z`), never
  through an edit of the layer. The declared values are module constants pinned by tests
  against the emitted text.
- **Budgets and their present shape.** The input is capped at 500 MiB before any read.
  The converted layer is capped at the same 500 MiB, checked after the exporter has
  emitted it: the 33.0.0 exporter builds the complete layer as one string, so peak memory
  scales with the emitted layer and an oversized delivery is fully meshed and serialized
  before it is refused and dropped. The ceilings of the owner decision are enforced; the
  tighter resource bound — an emission that stops at the ceiling, by a pre-flight size
  projection or an upstream writer API — is follow-up work recorded for the
  stored-reference slice, whose budgets must "support both ceilings with bounded resource
  use" (2026-12-12 decision).
- **The plain baked path.** The conversion runs the exporter without prototypes and without
  material-layer slicing (`instancing = false`, `layer_slicing = false`): every geometry
  occurrence is baked, so the layer composes without intra-file references. Instancing is a
  possible later size win for large models, an owner decision.
- **The report joins the two sides case-insensitively**: the input names entities in STEP's
  upper case, the layer renders the same schema names in mixed case (`IfcPlate`). Helper
  entities (units, placements, point lists, property sets) legitimately never yield a prim
  and are reported as skipped at class granularity; the report says what the layer emitted,
  not what the source meant.
- **Refusals carry fixed safe messages** (no paths, no converter-internal text), like every
  typed failure; the exact declared token of a refused schema is visible through
  `ifc-inspect`.

What this slice deliberately is not:

- **No stored-reference workflow beyond the current admission profile.** The converted layer
  attaches through the existing R01 wrapper like any foreign source (the end-to-end test
  attaches the fixture's layer and reads it back in millimetres after the correction), but
  the store's foreign-source and project budgets still bind at their current ceilings;
  raising them to admit a 500 MiB stored reference is the next slice, not this one.
- **No refresh, no attachments locator, no custom attributes UI, no cross-delivery
  matching** (XR-IDENTITY-001 stays out of the MVP workflow), and **no native editable
  import** (XR-READ-001): the layer is a reference, never an element.
- **No IFC2X3.** A declared schema outside IFC4 is refused; widening is an owner decision.

## What is implemented

```text
beamcraft ifc-inspect --source FILE
```

| Piece | Where | What |
|---|---|---|
| Bounded scanner | `beamcraft_ifc::read` (new module of the E02 crate; still std-only, `beamcraft-model` only) | `inspect(bytes) -> Inspection` with the pins and losses below; lenient framing for received files (CRLF, gaps in instance numbers, blank lines, several DATA sections); linear time; every allocation bounded by module constants |
| Command | `ifc-inspect` (family `ifc`, route `Ifc`, access `read`) | reads one file through the shared bounded reader (`source_file::read_file`, 32 MiB cap) and prints one JSON object; refuses on the common shape, exit 2 |
| Tests | `crates/ifc/src/read.rs` (unit), `apps/beamcraft-cli/tests/ifc_inspect.rs` (end to end through the real binary) | synthetic contributor-original IFC text only; nothing from any commercial product (`AGENTS.md` §1, §2) |

## The minimum input contract (executable)

The same bytes always answer with the same JSON. Refusal cases stop before any inventory.

| Fact or rule | Where | Notes |
|---|---|---|
| Original-byte SHA-256 and size | `source.sha256`, `source.bytes` | XR-SOURCE-002; the received filename stays descriptive (`header.file_name`) |
| Input cap | 32 MiB (`read::MAX_INPUT_BYTES`) | the same ceiling as a stored foreign source (`model::reference::MAX_SOURCE_BYTES`), because the received IFC bytes are the source evidence the workflow retains |
| Framing refusal | `NOT_A_STEP_FILE` (`INVALID_ARGUMENT`) | bytes that are not ASCII text at all, that do not start `ISO-10303-21;`/`HEADER;`, or that end without `ENDSEC;` and `END-ISO-10303-21;` — a truncated or undecodable delivery is refused, never pinned |
| Declared schema | `declared_schema.token`, `.recognized` | recognized means the IFC4 subset this crate writes and studies; any other declared token (IFC2X3, IFC4X3, …) is a `SCHEMA_OUTSIDE_STUDIED_SET` loss, not a refusal — the supported subset is an owner decision |
| Descriptive header | `header.{file_name,time_stamp,preprocessor_version,originating_system}` | `FILE_NAME` facts; omitted as a loss when unreadable or over 256 bytes; never version identity |
| Entity inventory | `entities.{count,names,unclassified,non_instance_lines}` | one instance per line is interpreted; multi-line instances are counted as unclassifiable lines, never guessed |
| Identity inventory | `global_ids.{count,distinct,duplicates,duplicate_samples,project_without_global_id}` | an `IfcRoot`-shaped GlobalId is a 22-character first-attribute string that decodes; duplicates are listed with the instance number and block nothing yet — matching across deliveries (XR-IDENTITY-001) is converter-level work |
| Declared units | `length_unit.{meters_per_unit,origin}` | the `IfcProject` → `IfcUnitAssignment` → `IfcSIUnit` chain in metres per unit (`project_units`); when there is no project or its chain is unreadable, the only distinct SI length unit present (`si_units_only`); when the declaration resolves but holds no SI length unit, there is **no fallback** — the declaration is authoritative and the gap is a loss |
| Non-SI units | `conversion_based_length_units` | names only (e.g. `INCH`); their factors are not interpreted here |
| Losses | `losses[].{code,detail}`, `losses_truncated` | capped at 64 entries; every deviation (non-ASCII bytes, BOM, multiple DATA sections, repeated instance numbers, dangling unit references, unknown units, schema outside the studied set, missing project, overlong lines) is counted or listed, never guessed away |

Refusals: `INVALID_ARGUMENT` (not an ISO 10303-21 physical file; URL or network path on its
text alone), `NOT_FOUND` (unreadable), `LIMIT_EXCEEDED` (over the cap). The command opens no
store and changes nothing; the same head-less answer is a pure function of the bytes.

## What is deliberately not here

- **No conversion, no converter, no USD output.** The F12 workflow converts the supported
  subset into an immutable USD reference root; which converter, which licence, which schema
  versions and which entity families are the owner decisions this study records as questions
  in the upstream issue. The scan above is the audit basis a converter will be pinned to.
- **No native import.** The separate editable-import requirement (2026-10-27 decision) needs
  its own contract; nothing here touches the kernel or the element model.
- **No IFC authoring changes.** The E02 writer and the E01 contract are unchanged; the new
  module shares the crate's lexical helpers only.
- **No identity matching across deliveries.** XR-IDENTITY-001 lineage rules stay
  unimplemented; the inventory only makes duplicates and missing identifiers visible.

## Limits

- One instance per DATA line: the scanner reads instance heads and the attributes of the few
  interpreted entities (`IfcProject`, `IfcSIUnit`, `IfcUnitAssignment`,
  `IfcConversionBasedUnit`). Instances split over several lines are counted as
  `non_instance_lines`, so a file in that form inventories partially and says so.
- GlobalId candidates are first-attribute strings of the exact 22-character form; a property
  name of that shape would also count. The class-level distinction needs the schema and is a
  converter-level concern.
- Units: SI length units only, with the schema's prefix factors. Per-representation contexts,
  true north and georeferencing are not interpreted.
