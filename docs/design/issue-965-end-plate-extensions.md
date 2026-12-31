# End plate extensions for #965

## What this slice is

One typed, owner-targeted operation of a built-in `end_plate_v1` (the fork record of #960): the
plate reaches further or less far beyond its beam, above and below. It extends
[the ownership note](issue-960-end-plate-ownership.md), which keeps the layout edit. The
reference clip of #947 shows the same two values edited on the component's own handles, 90 to
160 on both sides. Nothing of that product is reproduced here.

```sh
beamcraft preview-end-plate --store "$store" --target "$owner" \
    --extension-above 160 --extension-below 160
beamcraft update-end-plate --store "$store" --target "$owner" \
    --extension-above 160 --extension-below 160 --op-id "$edit"
```

`update-end-plate` writes one revision and one undo unit through the owner. The plate's contour,
its group, the generated holes of plate and column and the weld are one authored batch. The
ownership guard of the layer engine admits a second exact set of keys for it: the layout's five,
the plate's contour, and the line and the solid of the weld, both of them or neither of them. A
batch that carries one weld key alone, the contour without the layout, or any other key is
`DEPENDENCY_CONFLICT`, "incomplete end plate layout change". `move-plate-edge` on the owned
plate is refused as before: this operation does not go through the plain-plate edit.

## What an extension is

Measured along the plate's long local axis. The extension above is from the beam's highest
geometry to the plate's top edge; the extension below is from the plate's bottom edge to the
beam's lowest geometry. The beam is measured on its stored body. The plate keeps its width and
its thickness; neither is a parameter.

The plate must be a rectangle with four sharp corners in its own plane, with no bend and no cut,
and every hole on it must belong to the owner's group. The beam must meet the plate square, on one
straight span. The plate must not share its definition with another element. Otherwise the edit
is `UNSUPPORTED_GEOMETRY` and nothing is written.

## What the bolt pattern does

The row must run up the plate's long axis at equal stored intervals; its pitch and its two end
offsets from the plate's edges are kept. The stations are solved again from the new edges. Rows
are added or removed only when the new length takes a whole number of the stored pitch between
the same two offsets, to 1e-6 mm, and the count stays within what a group may hold. Any other
length is `INVALID_ARGUMENT` and nothing is written: the operation never invents a row. Each end
of the row travels with the edge its stations keep their offset from, so an edit of one edge
leaves the stations of the other edge where they were.

A single station without a stored pitch is accepted only when both end offsets can still be kept.
A pitched row cannot shrink to a single station, because that would discard the stored pitch.
Both refusals leave the model unchanged.

The pitch and the offsets are read from the model. The clip's own rule is not known, so the
regression uses synthetic values: five stations at 70 with 130 to each edge. No parity of row
counts with the clip is claimed.

## The weld

The weld is solved again in the same transaction. Its contact line is the outline of the beam's
end, and the edit moves no part of the beam, so the line comes out the same while the beam's end
still meets the plate whole: neither key of the weld is written. The command writes the line and
the solid of a weld together, never one alone, and the guard refuses a batch that carried one.

## Identity, replay and refusals

The owner, the plate, the weld, the group, the column and the beam keep their identities. The
hole records take their identities from the operation, as every generated hole does. A verbatim
retry replays and writes nothing. The same operation id with other values is `OP_ID_REUSE`. An
approved numbering freezes the joint for this edit as it does for the layout edit. A group id in
place of the owner, or a missing owner, is `NOT_FOUND`. The stored values themselves are
`INVALID_ARGUMENT`.

The preview decides the same edit against one verified head and writes nothing. The commit
decides again on its own base, so a preview is never a promise.

## Relation to the catalog of #964

This slice shares `end_plate_owner` in `crates/commands/src/bolt.rs` with the layout edit
introduced in PR #975. Both the preview and commit resolve the owner on their pinned base,
using the same lookup as the catalog layout edit. The engine extension remains independent of
the native window.

## Not in this slice

- The window. The catalog of #973 and the preview and apply of #964 are the place for the two
  values and for a drag on a handle. That work waits for the gate of #964 and is not started here.
- Width and thickness as parameters, a row that does not run up the plate, unequal intervals, a
  plate with corners, bends, cuts or holes of another owner.
- Any rule for where the rows go beyond keeping the pitch and the offsets.
