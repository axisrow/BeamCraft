# Bulk authoring from one document: `import-elements` (issue #854, slice 3)

`import-elements --file FILE --store ROOT` turns one JSON document of plates, holes, bolt groups
and welds into one revision of a store, and its reply says what became of every entry. It is the
bulk path of the batch authoring: an agent that used to issue one command per element, inside
session batches, authors a document instead.

## One prepare, one revision

A session batch drafts one command at a time, and every drafted command re-opens the accumulated
draft; its cost grows with the store for each command. `import-elements` follows `import-ifc`
instead: every entry is decided in memory, the changes are collected, and one `prepare` and one
publication land them. The stage is composed once, whatever the number of entries.

From the `copy_element` and group-array precedent (`array_selection`) it takes the derived
identities, not the draft batch: the operation id is the retry key, the operation of entry `i`
and the hole records derive from it, and a document that cannot land refuses whole.

## Entries are decided in document order

An entry is decided against the head plus the entries before it, so a bolt group or a weld can
name a plate of the same document. Every entry is decided by the engine function of its single
command, so their rules, caps and refusals hold unchanged:

| Entry | Decided by |
|---|---|
| `plate` | `admit_create_plate` (`CreatePlate`) |
| `hole` | `add_hole_after` (`AddHole`) |
| `bolt_group` | `create_bolt_group_with_members`, then `generate_holes` and `generate_member_holes` |
| `weld` | `Parts::plan` (`CreateWeld`) |

The model an entry reads is the head extended with what the document staged:

- `weld::parts_of` answers the kinds, labels and membership of the head; a staged plate, group,
  weld or assembly is added to them as it is authored.
- `bolt::Geometry` is the world geometry of the head; `Geometry::extend` adds the plates staged
  so far, once, at the first bolt group. A staged plate keeps the mesh it was created with, so a
  later group measures it before the holes it gained, as it measures a member.
- A part that gains a hole record keeps its current record in the import: a plate of the
  document is created with the records later entries gave it (as a copy of a drilled plate is),
  and a part of the head is written with `hole_records` and a new mesh.

## Per-entry report

A refused entry is skipped and named by its position, kind, identity, code and message; the
others are authored. Nothing is written for:

- a document that is not JSON, or whose `elements` is not an array;
- a document without entries;
- a document that names one element id twice: the report of a retry goes by the elements the
  accepted revision holds, which could not tell two entries under one id apart. A hole names the
  part it goes into and creates nothing, so it does not count;
- a document that creates more than 512 elements (below);
- a document that exceeds the stage budget of one revision (below);
- a document whose footprint passes the 4,096 entries of one revision while it is staged.

A document whose every entry was refused answers as a rejection (`INVALID_ARGUMENT`) whose
`diagnostics` carry the report. The success reply lists skipped entries first, at most 256
entries, with `entries_truncated`.

An entry that is not readable as its kind (a field missing, a field unknown) is one skipped
entry with `INVALID_ARGUMENT`; the other entries are still decided.

## The bound of one revision

The footprint of one revision holds 4,096 entries, and a created element costs 8 (one read, 7
writes), so one document creates at most 512 elements; a bigger one is refused before any work
with the bound named. The bound is the F04 contract, kept by the owner's decision of
2026-12-25. Holes are not counted: they write into parts the document or the head holds.

Two bounds of the layer engine hold a document before that one. Each refuses it whole after its
entries were decided; nothing is written, and the refusal names the remedy. Measured on this
tree, 2026-12-26, with the accounting of the layer engine itself, and held by tests:

- **Its observed footprint.** The layer engine keeps its own read and write set of one batch and
  refuses it past 4,096 entries, the number of the F04 cap. A plate costs it 12 entries: three
  reads (lifecycle, label and shape inputs) and seven writes under its id, and a read and a write
  under the digest of its body, where the import declares one read and seven writes. Plates that
  share one body share the last two and cost 10 each. So 341 plates land in one revision, 409
  when they are all alike, and the 512 is a ceiling no document of plates reaches.
- **Its bytes.** One batch of authored change holds at most 1 MiB (`validate::input_bounds`: 256
  bytes a change plus the arrays of the shape and the mesh). Measured with plates that share one
  body: a plate 1,152 bytes; a weld 256 for its own change, where a workshop weld between two
  parts of the head brings three more changes (an assembly and two relationships), 1,024 bytes in
  all; the first hole into a plate of the document 2,464 more and the second one in the same
  plate 2,176; a hole into a plate of the head 3,776; a two-bolt group 12,320.

A document of 1,000 entries made of 409 such plates with one hole each, a second hole in 181 of
them and one bad plate charges 409 × (1,152 + 2,464) + 181 × 2,176 = 1,872,800 bytes, and the
bytes refuse it. Made of 1,000 created elements, the footprint refuses it. So the acceptance
line does not hold today, and the slice closes against this documented bound. The bounds stay as
they are until upstream defines the contract.

## Document

```json
{"elements": [
  {"kind": "plate", "id": "<uuid>", "name": "Cleat",
   "contour_mm": [[0,0,0],[200,0,0],[200,300,0],[0,300,0]], "thickness_mm": 10,
   "translation_mm": [300,100,20]},
  {"kind": "hole", "element": "<cleat>", "hole": {"round": {"centre_mm": [100,200], "diameter_mm": 22}}},
  {"kind": "bolt_group", "id": "<uuid>", "name": "B1", "parts": ["<main>", "<second>", "<cleat>"],
   "fastener": "<digest>", "point1_mm": [350,250,0], "point2_mm": [450,250,0],
   "plane_normal_mm": [0,0,1], "spacing": {"pitch": {"count": 2, "pitch_mm": 100}}},
  {"kind": "weld", "id": "<uuid>", "name": "W1", "main": "<second>", "secondary": "<cleat>",
   "size_mm": 6, "location": "site", "side": "both"}
]}
```

- `plate`: `id` and either `contour_mm` or `width_mm` with `length_mm`; `thickness_mm`; optional
  `name`, `class`, `thickness_side`, `translation_mm`, `orientation_xyzw` and `material` (a digest
  of the head). Every point of `contour_mm` lies in the plate's own plane, `z = 0`: a contour out
  of it is refused, where `create-plate` would create a framed plate. Turn the plate with
  `orientation_xyzw` instead. A contour of fewer than 3 or more than 1,024 points is refused by
  the engine, as `create-plate` refuses it.
- `hole`: `element`, and `hole` as `round`, `rectangle` or `polygon`, for a plate of the head or
  of the document. A member hole is not an entry: `add-hole` remains its road.
- `bolt_group`: `id`, `name`, `parts` (the main part first), `fastener` (the digest of a
  definition of the head; absent for a hole group, which needs `hole_diameter_mm`),
  `point1_mm`, `point2_mm`, `plane_normal_mm` and `spacing`; the other inputs of
  `create-bolt-group` under their own names.
- `weld`: `id`, `main`, `secondary`, `size_mm`, `location`, `side`; optional `name`, `assemble`,
  `path_mm`, `all_around`, `contour`.

The document is capped at 8 MiB and at 65,536 entries. Both caps are refused before anything is
kept for an entry.

## Replay and limits

- The same `--op-id` with the same bytes replays (`elements_import_replayed`): the reply names
  each entry as authored exactly when the accepted revision holds what it creates and the
  revision before it did not, so an entry refused for an identity the head already held stays
  refused on the retry. The fingerprint compared is the one the revision's evidence pinned, so
  other bytes under the same id are `OP_ID_REUSE`.
- Inside a session batch the command is refused, as `import-ifc` is.
- Not in this slice: members (`import-ifc` is their road), corner treatments and bent plates, a
  catalogue lookup for the fastener, a hole on a part that shares its definition with other
  instances (P11; `add-hole` serves it), and a lift of the footprint bound.
