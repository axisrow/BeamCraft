# T03 transform operations

Date: 2026-10-31. Status: **implemented; the profile-handedness honesty limit below is the one
open detail.** Branch `feat/t03-transform-ops` (fork delivery for
axisrow/BeamCraft#202), based on `origin/master` `e8c58f87`.

Plan row: T03 / M, depends on V05 (merged), P10, P11. Result: copy, move, rotate, mirror and
arrays, by vector or two points, linear and polar. Acceptance: one undo step per operation;
links and quantities remapped.

## What is implemented

```text
beamcraft update-element --store ROOT --id UUID --move-from P --move-to P
beamcraft update-element --store ROOT --id UUID --rotate-about P --rotate-axis V --rotate-angle RAD
beamcraft update-element --store ROOT --id UUID --mirror-point P --mirror-normal V
beamcraft copy-element   --store ROOT --id UUID --copy-from P --copy-to P
beamcraft copy-element   --store ROOT --id UUID[,UUID...] --rotate-about P --rotate-axis V --rotate-angle RAD
beamcraft copy-element   --store ROOT --id UUID[,UUID...] --mirror-point P --mirror-normal V
beamcraft transform-elements --store ROOT --id UUID[,UUID...] (one of the move, rotate or mirror forms)
beamcraft array-linear   --store ROOT --id UUID[,UUID...] --direction V --distances "2*5000 3000"
beamcraft array-polar    --store ROOT --id UUID --count N --point P --axis V --angle RAD
```

| Area | What exists |
|---|---|
| `beamcraft_model::command` | `ElementPatch` gains the relative fields `rotate` (`ElementRotate`: pivot, axis, angle), `mirror` (`ElementMirror`: point, normal) and `move_mm`; each refuses any absolute placement field and any second relative transform in the same patch, and appends its own versioned fingerprint bytes only when present. `ArrayElements { source_id, name, new_ids, step: ArrayStep }` with `Linear { direction, spacing_mm }` and `Polar { point_mm, axis, angle_rad }`, one to `MAX_ARRAY_COPIES` (100) distinct identities. |
| `beamcraft_engine::transform` | `rotate_placement` (world-axis rotation composed on the placement side), `mirror_placement` (`R' = A·R·L`, `t' = A·t + c` through a local body symmetry `L`), `mirror_plate_local` (side flip + reflected cuts), `mirror_member_local` (reflected two-point path + cuts + re-encoded section position and roll), `array_placements` and the array copy builders over the P05 copy rules. |
| `beamcraft_engine::update` | The patch applies the relative fields: a rotate or a move stays placement-only; a mirror is a shape effect (the side, the cuts and a straight member's path are re-encoded, so the body is rebuilt). |
| `beamcraft_commands::edit` | A mirror authors `Change::ThicknessSide` (plates) and `Change::Cuts` (either kind) beside the mesh. A relative transform replays exactly when the head is still the revision the operation itself committed; any later edit is `OP_ID_REUSE`. |
| `beamcraft_commands::array` | One batch: every copy is an independent P05-style duplicate with fresh identities, freshly minted records and the source's level, authored and verified in a single revision (one undo step). The declared footprint is the union of the per-copy footprints and is checked against the layer engine's write set; unsupported source links refuse with `DEPENDENCY_CONFLICT` (DV-REL-011). A group of sources is `array_selection`: one array per source inside one batch, so the group is one revision too (#854). |

## Decisions

- A move stays the placement patch (P08); the two-point form is a relative `move_mm` the
  engine composes with the current placement, so a retried command is decidable: the head must
  still be the revision the operation committed, otherwise `OP_ID_REUSE`. The same history
  criterion covers `rotate` and `mirror`, whose would-be result cannot be recomputed from a
  head it already transformed.
- A mirror is not rigid, so it is re-encoded through a symmetry `L` of the element's local
  body: the world result is the exact mirror image of `A·R·L·(L⁻¹·local) = A·R·local`. For a
  plate `L` is the local `z = 0` reflection: the thickness side flips (top and bottom trade
  places, middle is its own image, the absent side reads as top and comes back explicit) and
  the plane cuts reflect; contour, holes and corner treatments are through-thickness or
  in-plane and stay. For a straight member `L` is the reflection across the plane
  perpendicular to the axis: the path reflects, the cuts reflect, and the section placement is
  re-encoded for the reversed sweep direction — the end offsets stay at their ends (the
  kernel's net length is asymmetric in them and the reflected path keeps the start anchor),
  the across-width pair stays (the sweep frame's `X_m` flips when the path direction reverses
  and mirrors it already), the depth side flips with its offset negated, and the roll becomes
  `pi - roll` (the negated roll composed with the half turn the flipped sweep frame applies).
  Record identities are untouched. A mirror never shares a patch with a path replacement: one
  path, one symmetry.
- A polybeam or a curved member refuses a mirror with `UNSUPPORTED_GEOMETRY`: a bent path has
  no expressible mirror symmetry in the authored fields. A plate with bend records (A10)
  refuses for the same reason: the curl of a fold or a roll about the mid-plane reflection has
  no authored form; negating a fold's angle alone would cover folds, but a roll carries no
  direction field, and one honest rule for the whole bent body was preferred. A member with
  hole records (A04.2) refuses too: the hole polygons live in a face's own frame, which has no
  face-aware mirrored encoding yet.
- An element that shares an instance definition with others (P11) refuses a mirror with
  `DEPENDENCY_CONFLICT`: the mirror re-encodes the element's own authored path, roll and section
  position, and the other instances would take the mirrored body under their unmirrored authored
  state. A mirror is per element, as a split is.
- **Honesty limit:** the profile definition is not mirrored. The re-encode is exact for every
  section symmetric about its own height axis — every parametric family (the I, the channel,
  the hollow and the cold-formed ones) and such a custom outline — which is why a channel
  member mirrors exactly instead of rendering as a translated copy (visual audit issue 562,
  item 4). A section with no height symmetry (an L, a Z, an asymmetric custom outline) keeps
  its profile handedness: the mirror renders the true image composed with the section's own
  height flip. A mirrored-profile definition (or a mirror flag on the part) belongs to a
  later task.
- Arrays create independent duplicates, never instances: a shared-definition array is a
  follow-up to P11, not part of the T03 acceptance. A weld or a bolt group refuses an array
  (its element links do not carry over, DV-REL-011), as for a copy.
- An array is one revision: the batch authors every copy at once and the strict verifier
  checks the whole write set, so one undo step takes every copy back (tested).
- A group of sources is one command (#854, 2026-12-25): `array-linear --id UUID,UUID` arrays
  every source by the same step inside one batch and publishes the whole group as one revision,
  the way `copy-element` copies a selection. The per-source operation and revision identities
  derive from the caller's operation id, so a retry rebuilds the same request; one source stays
  the plain array, and a source named twice is arrayed once. A refusal of any source refuses the
  group and publishes nothing. The copies join no assembly, also when the sources are assembly
  members. Two budgets bound a group as they bound any write: the reply lists every copy, so
  300 member copies answer in full and 310 land with the short `committed` line of the reply
  budget (400 plate copies do too); the footprint budget of the batch (4 096 entries) passes
  five sources of 100 plate copies and refuses six whole. `array-polar` keeps one source.
- The quantity records of a copy are the source's body remapped to the copy's identity; the
  level link follows every copy (tested end to end through the `levels` listing).

- A linear array takes its distances as a grid does (2026-12-28,
  [#845](https://github.com/Apibim-com/BeamCraft/issues/845)): `2*5000 3000` is two copies 5000 mm
  apart and a third 3000 mm further. `ArrayStep::Linear` holds one distance per copy, and the
  direction only gives the direction: its length no longer scales the spacing.
- A selection is moved, turned or mirrored whole by `transform-elements`, as one revision and one
  undo step (#845). Every part takes the relative patch of `update-element`. A bolt or hole group
  whose parts are all selected keeps its identity: its line, plane and rows take the same
  transform and its holes are cut again. The frame of a group is right-handed, so a mirror also
  negates its offset on the plane and its rotation and reverses its row spacings. A group that
  joins a part outside the selection follows the rules of a single edit. Welds and assemblies
  name parts, so they stay. A refusal of any part refuses the selection.
- `copy-element` takes the same rotation and mirror (#845): the copy is made in place, with the
  bolt groups and welds a copy carries, and transformed in the same batch.
- In the window the Move and Copy tools have a method: by two points, rotate or mirror (#845). A
  rotation asks for a centre, an angle and an axis of the work plane, Z unless another is chosen. A
  mirror asks for a line of two points; the mirror plane stands on the work plane. The coordinates,
  the copy offset and the direction, centre and axis of an array follow the
  [axes of the work plane](v08-work-planes.md), which the corner of the view shows, and not the
  view.

## Evidence

`apps/beamcraft-cli/tests/transform.rs` (12 end-to-end tests): a rotation turns the placement,
replays from the head revision and is one undo step, and refuses an absolute placement field
in the same patch; a plate mirror re-encodes the side and the cut, rebuilds the body, and
leaves the published base untouched by the draft; a member mirror reflects the path and a
polybeam refuses; a linear array of a level-assigned plate creates the copies at the stepped
placements with the level link on each, shares the body, and one undo removes them all; a
polar array rotates each copy about the axis and refuses a zero angle or direction; the
two-point move and copy equal the vector forms and are exclusive with them; since #854, a
linear array of several sources names the group, is one revision and one undo step; a group
retries by its operation id and refuses whole; ten members of an assembly array over sixteen
axes into 160 copies of one revision, and `session.rs` carries the group line inside a batch.
Engine unit tests
cover the quaternion, mirror and array math and the patch effects; `update.rs` covers the
patch-level side flip and the polybeam refusal.

## Not done

- Mirrored-profile definitions for sections without a height symmetry (the honesty limit
  above).
- Arrays that instance a shared definition (P11 follow-up).
- A group `array-polar`, and naming an assembly by its own id:
  the command names the parts, and `assemblies` lists them (#854).
- Several sources in the window's Array tool, and bolt groups or welds in an array.
