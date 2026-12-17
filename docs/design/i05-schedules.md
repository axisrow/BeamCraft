# I05 schedules by attributes

Contributor-original Rust and synthetic fixtures, MPL-2.0.

A schedule is a declarative template over the same verified read that `export-bom` uses: columns
from standard report fields and typed user attributes (I04), one optional element filter,
grouping and totals, rendered as CSV and HTML. The acceptance — unknown and stale shown,
reproducible — means an element never disappears because an attribute is missing, blocked or
stale, and the same store head plus the same template render byte-identical output. The
template travels as a version-1 JSON document, given as a file or stored in the model as a
named definition.

## Layers

```text
beamcraft_engine::schedule  pure computation: a template and typed rows in, the element table
                            and the group table out, with CSV and HTML rendering and the
                            filter evaluator (strings and cells, no I/O)
beamcraft_commands::schedules    maps one Inspection (plates and members) plus the pinned I04
                            attribute state of the same revision to engine rows; decodes the
                            template and the filter rule
beamcraft schedule-export   CLI command: verified head -> filtered rows -> CSV/HTML files
```

The engine module knows nothing about USD, stores or definitions, mirroring
[the E03 note](e03-bom-reports.md): report rules live there over neutral `CellValue` cells and
are unit-tested headlessly; the adapter fills the cells; the command writes files.

## Template

A template is a JSON document, so a schedule is reproducible from two plain inputs:

```json
{
  "version": 1,
  "columns": [
    {"column": "mark"},
    {"column": "profile"},
    {"attribute": "Paint_status"},
    {"attribute": "Count", "total": true}
  ],
  "filter": {"key": "profile", "op": "eq", "value": "PL10"},
  "group_by": ["profile"],
  "sort_by": ["mark"]
}
```

* `columns` (1..64) selects one `{"column": TOKEN}` standard field or one
  `{"attribute": NAME}` user definition per column, with an optional `"total": true`.
  Standard tokens are the E03 CSV header tokens: `mark`, `element_id`, `kind`, `name`,
  `profile`, `material`, `length_mm`, `area_mm2`, `volume_mm3`, `volume_m3`, `mass_kg`, plus `user_mass_kg` and `user_volume_mm3`: the values the user
  entered (F04 section 4), never merged with the computed columns, empty and counted as unknown when absent.
* `filter` compares the template's own columns by key. Closed operators: `eq`, `ne`, `lt`,
  `le`, `gt`, `ge`, `contains`, `starts-with`; text admits equality, substring and prefix,
  numbers and integers admit equality and order, booleans admit only equality, and a literal
  of another type refuses. A missing, blocked or stale cell never matches, `ne` included.
  Rules are `all`/`any` groups of comparisons, at most 256 nodes and depth eight, admitted
  against the template before any row is evaluated. This is a deliberately minimal evaluator,
  not a second general rule engine: it shares the template's columns, the schedule's cell
  types and the V14 matching semantics for the cases it covers; full saved-filter parity
  (named rules, view bindings, UUID selectors) stays with V14 and is a separate task.
* `group_by` and `sort_by` reference columns by the same keys. Sorting defaults to
  `element_id`; the element id is always the final tiebreaker, so the order is total. Missing
  cells sort before present values.
* An attribute name resolves against the pinned schema, exactly and case-sensitively. A
  column naming an unknown definition stays in the schedule with empty cells and is listed in
  the command's `unknown_columns` result — shown, never dropped; a `total` on such a column
  refuses, because an unknown column has no values to sum, and a filter naming it refuses.
* `total` admits numeric standard fields and `number`/`integer` attribute definitions only;
  text, choice and boolean columns refuse. Integer totals are exact `i64` sums with an
  overflow refusal; number totals are f64 sums in row order; unknown cells never enter a sum
  and are counted next to it, `mass_kg` included. There is no unit conversion, as in I04.

## Unknown and stale shown

Only active engineering elements of the BOM universe (plates, beams, columns of the verified
head) are scheduled. Within that universe a row is never dropped:

* A missing, blocked or undecodable value renders as an empty cell — never zero, never a
  default. This covers stale values in both forms the storage produces: a value left by an
  undefined definition, and a stored value whose type no longer matches its definition (for
  example after the definition was undefined and redefined with another type).
* Every totalled column counts its unknown cells; the group table carries `<label>_unknown`
  next to each total, the generalization of the BOM's `mass_unknown`.
* An unknown attribute definition shows up as the named empty column plus the
  `unknown_columns` list in the JSON result.

## Reproducibility

The element table sorts by the template's `sort_by` columns with the element id as the final
tiebreaker; groups follow first-seen order of the sorted rows and group keys are the rendered
cell strings, so equal labels group together without float-equality traps. Text cells compare
in the natural order of the report labels (digit runs compare as numbers, so `PL8` precedes
`PL20` exactly as in the BOM table, axisrow/BeamCraft#562 item 39). Output carries no timestamps, tool name or
version. A standard quantity column renders at the display precision shared with the BOM's
CSV cells (two decimals for mm/mm2/kg, nine for m3; a non-zero value below that precision
keeps four significant digits instead of printing 0); every other number renders in the
shortest round-trip form with a `.` and no separators (axisrow/BeamCraft#490, axisrow/BeamCraft#562 item 40). Same head, same
template file: byte-identical CSV and HTML.

## Files

`elements` file — one row per element, header = column labels (an attribute may repeat a
standard token; values still differ per column):

```csv
mark,profile,Paint_status
```

`summary` file — one row per group: the group columns, `count`, and for each totalled column
its sum (empty when no known value contributed) and `<label>_unknown`.

The HTML file renders both tables of the same schedule as one deterministic document: fixed
headings, plain tables, the five HTML entities escaped, no styles or scripts.

All files follow the E03 write discipline: everything is rendered before the first file is
created, every path is reserved with `create_new` before any bytes are written, and a refusal
on any path leaves nothing on disk.

## Command

```text
beamcraft schedule-export --store ROOT (--template FILE.json | --schedule NAME)
                          --out SCHEDULE.csv [--summary GROUPS.csv] [--html SCHEDULE.html]
```

It reads and verifies the head exactly like `export-bom` (a store without a revision refuses;
rows cap at `MAX_ELEMENTS`). The attribute state is pinned first and the inspection must name
the same revision, so quantities and attribute values are one head. The JSON result names the
revision, row and group counts, `unknown_columns` and the written files. Exactly one of
`--template` and `--schedule` is accepted; a stored template renders through the same decode
as its file, so the two forms are byte-identical over one head.

## Stored templates

A template is also a shared, owned model entity, as the M5 delivery decision requires:
`schedule-define --store ROOT --name NAME --template FILE.json` saves the admitted document
under `/World/Definitions/Schedules/<name>` as one `steel:schedule:template` string property
(version 1 JSON, the same 64 KiB bound as the file form, stored byte-for-byte as submitted).
The name is a USD identifier like an attribute name. Define-time admission is the file
form's admission against the pinned attribute state; a duplicate name refuses, a malformed
or oversized document refuses, and nothing is stored on a refusal. `schedules --store ROOT`
lists the stored templates in name order, `schedule-undefine` removes one (nothing
references a template structurally, so the removal has no blockers and an export naming it
refuses afterwards).

Definitions share the attribute schema's conflict domain: one definition-scope edit at a
time, never a conflict with an element edit, and the same `shared_authorized` rule (the
schemas are shared data). The definitions are ordinary USD prims of ordinary revisions, so
they carry footprints, commit and undo with every store command. Like the attribute schema,
a stored template is not rebaseable yet: the rebase property mapping refuses definition
deltas as unsupported. When the attribute state moves under a stored template, the store
form keeps the file form's honesty: the column stays, renders empty and is named in
`unknown_columns`; the stored document itself is never rewritten.

## Not done

Grand-total rows, bolts/welds/assembly-level schedules, more renderers, any unit conversion
(I04 has none) and full V14 filter parity (named saved rules, view bindings, selectors
beyond the template's own columns) are follow-ups. The property editor and native UI face
are separate tasks.

## Evidence

`cargo test -p beamcraft-engine schedule` (template admission, sorting determinism, grouping,
totals with unknown counting, exact integer sums, filter admission and matching, CSV/HTML
escaping and byte-determinism), `cargo test -p beamcraft-cli --test cli schedules::` (real
binary: a store with members, plates, definitions and values; a filter narrows rows; grouping
and totals match the element table; an unknown attribute column stays and is named; a stale
value after redefinition is an empty counted cell next to a fresh value; two runs render
byte-identical files; refusals: no revision, unknown standard token, total on text, filter
naming an unknown column or carrying a wrong literal, existing output file, unknown option),
`cargo test -p beamcraft-cli --test cli schedules_store::` (real binary: a defined template
is a model definition whose document the prim carries verbatim; the stored and file forms
render byte-identically; the same operation replays; duplicate define, missing or repeated
undefine, bad name, unknown or both-sources export and malformed document refuse honestly;
an attribute undefined after the define leaves the stored template intact with its column
named in `unknown_columns`).
