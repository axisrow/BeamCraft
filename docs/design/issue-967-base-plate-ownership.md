# Base plate ownership for #967

## Built-in base plate v1 in the fork

[Issue #967](https://github.com/axisrow/BeamCraft/issues/967) (947.5 of
[#947](https://github.com/axisrow/BeamCraft/issues/947)) binds one plate under one column to
the anchor rods that hold it down. It follows the end plate of
[#960](issue-960-end-plate-ownership.md): existing steel commands make the geometry, one
record owns it, and the same layout edit drives it. There is no second generator and no
template library ([#856](https://github.com/axisrow/BeamCraft/issues/856) stays separate).

The clip shows a plate with four anchors under every column base and no base plate parameter
(issue 961, observation O5), so no base plate dimension is a source dimension. Every value in
the fixture below is a fixture value.

## An anchor is not a bolt

A fastener definition has a third kind beside `bolt` and `screw`: `anchor`, a cast-in anchor
rod of a base plate. It has no head. The head values of its definition are its top nut, which
is the nut at its embedded end, so an anchor carries one nut for both ends and the admission
refuses a top nut of another size. In the stack of [A14.2](a14-2-fastener-geometry.md) the
anchor is a washer and a nut above the plate, the rod through it and a washer plate and nut
at the end of the rod.

Three rules keep an anchor apart from the ordinary bolt of its thread:

- **The length is fixed.** `auto` picks the shortest listed length that passes the parts it
  crosses, which for an anchor is a rod holding nothing. `INVALID_ARGUMENT`, field
  `length_mm`. The embedment is a design input.
- **The embedded nut stays at the end of the rod.** A bolt's nut stack is drawn on the far
  face of the joint it clamps; an anchor's is not moved to the underside of the plate.
- **The hole is oversize.** The definition's clearance is the hole of the base plate.

`environments/europe/din-fasteners.usda` ships `ANCHOR-M30`: the DIN EN ISO 4032 nut (46
across flats, 25.6 high) and the DIN EN ISO 7089 washer (56/31/4) of the M30 row at both ends
of an M30 threaded rod. The clearance of 6 mm, the lengths 300/400/500/600 and the thread
protrusion are contributor defaults; the row declares no grade. Provenance is in
`ATTRIBUTION.md`. The M30 bolt of the same set is unchanged: a head 18.7 high, a 33 mm hole
and lengths 75 to 150.

## Bind a base plate

Use `run-script --atomic-base` with three lines, each with its own operation ID: create the
plate, create the anchor group over the plate alone with `--length-mode fixed`, then finish
the draft with the binding below. Substitute the three exact element IDs and the component's
new UUIDv7. The plate's top face is where the anchors bear: give the group its points on that
face and `--plane-normal` pointing down into the foundation.

```sh
beamcraft record-create --store "$store" --kind base_plate_v1 --name BP1 \
    --new-id "$owner" --scope "$column,$plate,$anchors" --op-id "$bind"
beamcraft record-list --store "$store"
beamcraft update-bolt-group --store "$store" --target "$owner" \
    --row-spacings 160 --op-id "$edit"
beamcraft check-model --store "$store"
```

The record UUID is the persistent component ID. Its versioned record type and three ordered
IDs use the existing USD record and scope fields. Geometry and parameters stay on the bound
elements: the fastener, the length, the points and the offsets on the anchor group, the size
and thickness on the plate. Read them through `bolts` and `inspect-elements` using the IDs
from `record-list`.

The engine checks the binding when the record is created and again on every reopen:

- the column is a column and the plate is a plate;
- the anchors role is a bolt group whose only connected part is the plate;
- the definition that group pins is of the anchor kind: an ordinary bolt group there is
  `INVALID_ARGUMENT`, and the whole draft is discarded with its plate and its group;
- no other base plate owns the column, the plate or the anchors (`DEPENDENCY_CONFLICT`).

Creating the binding also refuses a group that does not drill, a group of more than one
transverse interval, and a plate or column whose numbering is approved.

## Edit through the owner

Only the stations along the row and the single transverse gauge are editable through the
owner, exactly as for the end plate: `update-bolt-group --target OWNER` resolves to the
anchor group, and any other change, a rename included, is `INVALID_ARGUMENT`. The owner, the
plate and the anchor group keep their IDs; the hole records are derived from the edit's
operation ID, as for every generated hole ([A14.4](a14-4-generated-holes.md)).

The group by its own ID, the plate, the column and the record refuse every other write
(`DEPENDENCY_CONFLICT`, `base plate is driven: edit the owner layout`): a direct edit of the
group, a move of the column, a new thickness of the plate, a deletion. Labels and user
attributes stay independent. A retry of an accepted edit replays; the same operation ID aimed
at the group instead of the owner is `OP_ID_REUSE` and writes nothing. After a numbering
approval a fresh owner edit is refused while the accepted one still replays.

The column is guarded for its identity, section and pose, not for its holes. The holes a bolt
group drills into it belong to that group: the transaction that places the group writes the
column's hole record and mesh with it and nothing else of the column, whichever component is
bound first. An end plate can therefore be created on a column that already carries its base
plate ([#983](https://github.com/axisrow/BeamCraft/issues/983)), and until an end plate is bound
an ordinary group drills that column too. Removing such a group is not admitted.

The base plate has its own guard beside the end plate's, and the end plate's code is not
touched: a write that names an owner must be exactly one complete owner edit of that owner's
component, and for the other component it is any other write.

## The fixture

[The CLI fixture](../../apps/beamcraft-cli/tests/bolt_groups/base_plate.rs) is synthetic. A
300 × 300 I-column with a 12 mm web and 15 mm flanges starts on a 560 × 400 × 20 plate whose
top face is `z = 0`. Four `ANCHOR-M30` rods stand 80 mm inside the long edges, two stations
400 apart and one gauge of 200 across, each 400 mm long from its top nut to the end of its
rod. They pass beside the flanges and never drill the column.

| Checked through the real binary | Value |
|---|---|
| Holes of the plate, in its own frame | four, radius 18, at U = 80 and 480 |
| Anchor group | one part (the plate), fixed length 400, clearance 6 |
| Hardware above the plate | 29.6 mm: the washer and the top nut |
| Rod below the top nut's far face | 400 mm, its end 370.4 mm under the plate's top face |
| `check-model` | green |

The test refuses a missing role, a swapped role order, an anchor of automatic length and the
M30 bolt in the anchors role, each without a write; edits the gauge through the owner from
200 to 160 and back; refuses a gauge of 520 that falls outside the plate; proves the driven
writes, the replay, `OP_ID_REUSE`, undo and redo, an edit from a fresh process, and a second
base plate on the bound column. Every state is read back by independent processes.

The same file holds the reverse creation order of issue 983. The column is 320 wide there,
as in the forward-order test of #984. The base plate is bound first and the joint of
[#960](https://github.com/axisrow/BeamCraft/issues/960) is then created in one revision: the
test was refused at the joint's bolt group before the fix. It checks that the base plate is
as it was bound, that every unrelated write is still refused, that a mirrored joint on the
far flange meets the end plate's guard once the first is bound, that both owners edit their
layouts, and that the joint is one undo unit. A second test places an ordinary group on the
bound column, edits it by its own id and lists what stays refused around it.

## Outside this fork slice

- The native window lists end plates in its component catalog (#973). Selecting a base plate
  or its anchors, and editing it there, is the open part of #967.
- There is no grout bed and no foundation element: the rod below the plate ends in the
  model's empty space. The plate's size and thickness, the anchor length and the positions of
  the row are not editable through the owner, as for the end plate (#965).
- One column hosts one base plate. There is no detach, no stiffener, no levelling nut and no
  square anchor plate: the embedded end is a washer and a nut.
- [Semantic anchors](https://github.com/Apibim-com/BeamCraft/issues/821), the
  [definition format](https://github.com/Apibim-com/BeamCraft/issues/825) and
  [bulk and UI operations](https://github.com/Apibim-com/BeamCraft/issues/826) remain outside
  the built-in transaction.
