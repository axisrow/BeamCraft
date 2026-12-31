# End plate ownership for #946 and #947

## Built-in end plate v1 in the fork

[Issue #960](https://github.com/axisrow/BeamCraft/issues/960) uses the fork owner's
decision of 2026-12-30 for one built-in layout. The [upstream H01 roadmap](https://github.com/Apibim-com/BeamCraft/issues/818)
and [#856 template library](https://github.com/axisrow/BeamCraft/issues/856) remain separate.
The fixture calls the existing steel commands, including their actual placement and drilling
decisions. There is no second generator.

Use `run-script --atomic-base` with four lines, each with its own operation ID. Create a
plate, a workshop contact weld (beam main, plate secondary, automatic assembly) and a
two-column bolt group drilling column then plate. Finish the draft with the binding below.
Substitute the five exact element IDs and the component's new UUIDv7. The same operation
can bind existing compatible geometry. The engine checks the role links, shared workshop
assembly, approval state and exclusive output ownership. If binding fails the draft is
discarded, including its geometry.

```sh
beamcraft record-create --store "$store" --kind end_plate_v1 --name EP25 \
    --new-id "$owner" --scope "$column,$beam,$plate,$weld,$group" --op-id "$bind"
beamcraft record-list --store "$store"
beamcraft update-bolt-group --store "$store" --target "$owner" \
    --spacings 60,60,60,60,60 --row-spacings 170 --op-id "$edit"
beamcraft bolts --store "$store"
beamcraft check-model --store "$store"
```

The record UUID is the persistent component ID. Its versioned record type and five
ordered IDs use the existing USD record and scope fields. The pinned fastener, offset,
pitch list and gauge stay on the owned group. Read them via `bolts` using the
`bolt_group` ID from `record-list`. Plate and weld dimensions remain on their respective
elements. A14.4 hole operation IDs still identify the edit and serial. They are distinct
from the stable owner, plate, weld and group IDs. A retry of an accepted edit replays
only when it repeats the recorded request: the same operation ID aimed at the group
instead of the owner is `OP_ID_REUSE` and writes nothing. The replay decision precedes
the role-state checks, so an accepted edit still replays after a numbering approval
changes the joint; a fresh edit after that approval is refused.

Only longitudinal spacing and the single transverse gauge are editable through the
owner. Editing a bound role's geometry, the joint assembly, deleting an output or
owner, or changing input placement independently is refused. Labels and user
attributes remain independent.
There is no detach, member-driven resize, formula language, automatic gauge selection,
numbering reassignment or UI beyond the two typed values below in this slice. Do not
identify a component by its assembly or by proximity. The engine refuses a second binding
whose plate, weld or group already has an owner. A column hosts the drilling of its two
faces since [issue 966](issue-966-owned-ribs.md): the second end plate sits on the face
opposite the first, and the layout edit of one side keeps the holes of the other.
Both joints and their bolt groups must exist unbound before binding either side; creating
the second bolt group after the first binding is a refused write to the driven column.
A selection of a shared role alone does not identify a unique owner.

In the native window, Menu → Catalogs → Component catalog (or Ctrl+K → component) lists the
saved owners, or resolves one from the selected roles. With one owner on display the form
takes the two editable values, the station intervals and the gauge. Preview asks the
isolated worker what they drill on the displayed revision: the same owner resolution, role
state, placement and hole decisions `update-bolt-group` commits with, without a write. Apply
sends only the solved values as one owner edit and reads the owner back from the revision it
made. The reply names that revision by its manifest digest. If the reload shows another one,
because the model moved on or was undone meanwhile, the owner is read from the revision on
screen and the note says so: values are never passed off as the ones the edit stored. After a
failed reload nothing is read and the catalog reports the mismatch. The store watcher reloads
the window for the catalog's own commit too, so a reload in flight is never read as a changed
model: only another revision landing on screen is. Apply is offered only when
the solved values differ from the stored layout, and a field that still shows the stored text
keeps the stored number at its full precision. Cancel or Esc
discards the form; the dialog stays, with every control that would replace it, while its own
write runs, because its outcome would be unknown. The catalog shows the engine's own refusal
for a layout that does
not fit, an approved joint, a role that is not an owner or a revision that is no longer
displayed. A solve is a preview, not a promise: the commit decides again on its own base.

The M20 regression uses the project's European library, 22 mm holes, the owner's exact
reference plate PL20*210 with a 502.5 mm length, 55 mm longitudinal end offsets, and
synthetic supports. Gauge 115 with four stations equally spaced across 392.5 mm gives
eight holes per host. Gauge 170 with six equally spaced stations across the same span
gives twelve. Both ends retain a 55 mm offset.
The original pattern is then restored. The column and plate contact check can return
`PART_CLASH unknown` at these counts. No green check or design adequacy is implied.

## Earlier unbound baseline

Run from the repository root with an empty application configuration directory.

```sh
BEAMCRAFT_CONFIG_DIR="$(mktemp -d)" cargo test --locked -p beamcraft-cli --test cli bolt_groups::end_plate::
```

The [real CLI fixture](../../apps/beamcraft-cli/tests/bolt_groups/end_plate.rs) uses the
synthetic #949 frame. Coordinates and distances below are millimetres. The vertical column
has its near flange face at Y = 150. The beam starts at (0,162,500) facing +Y. The plate
is 180 × 300 × 12, with origin (−90,162,350), U along +X and V along +Z. The workshop
contact weld has the beam as main part and the plate as secondary. The column and plate
are the ordered drilling targets. The beam is never drilled.

1. `run-script --atomic-base` stages plate, weld with automatic assembly, and bolt group.
   [execute_atomic](../../apps/beamcraft-cli/src/script_cmd.rs) opens one pinned draft
   and commits once. A stale base is refused. The script does not survive as a model rule.
2. `update-bolt-group` targets the persisted group ID. Its line runs up the plate centre
   from V = 0 to 300. The start offset is 50. One interval of 200 gives two stations.
   Two intervals of 100 give three. One transverse spacing (gauge) of 130 then
   140 gives two columns at U = 25,155 then 20,160. The gauge is bounded here by the
   synthetic plate. These are fixture dimensions, independent of the reference product.
3. [decide_update](../../crates/steel/src/engine/bolt.rs) validates and places against
   member and plate inputs and derives the edit footprint. The [command adapter](../../crates/commands/src/bolt.rs)
   uses `regenerated_holes` to replace this group's records on both hosts. Each hole's
   `generated_by` points to the bolt group. [derived_op_id](../../crates/steel/src/model/command.rs)
   uses the edit operation and serial, plates first, then members. Replay preserves those
   IDs. A new edit can change every hole operation ID even when it restores the same mesh.
4. A gauge of 260 fails with `INVALID_ARGUMENT` without advancing the head. The corrected
   request can reuse that operation ID. The test compares reopened records after replay,
   undo and redo, checks removed volumes and hole centres, and returns to four holes per
   host with the original mesh digests. The assembly, weld and beam remain unchanged.

The fixture requires green `check-model` results. A larger trial on the same frame
(offset 50, spacings 60,80,60 and gauge 110 or 130) returned `unknown` for `PART_CLASH`
between column and plate due to unresolved contact predicates. The smaller baseline covers only four and six bolts.

## Outside this fork slice

Full [semantic anchors](https://github.com/Apibim-com/BeamCraft/issues/821) and
[role-keyed hole reconciliation](https://github.com/Apibim-com/BeamCraft/issues/822)
remain outside this binding. The upstream [definition format](https://github.com/Apibim-com/BeamCraft/issues/825)
and [bulk and UI operations](https://github.com/Apibim-com/BeamCraft/issues/826) have
no role in the built-in transaction. Independent acceptance must use the owner ID,
compare reopened records and verify refusals against the same head.
