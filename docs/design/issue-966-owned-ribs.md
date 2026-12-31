# Owned ribs and the two sides of a joint

Slice of [issue 966](https://github.com/axisrow/BeamCraft/issues/966) (947.4), parent
[issue 947](https://github.com/axisrow/BeamCraft/issues/947). It extends
[the end plate ownership of issue 960](issue-960-end-plate-ownership.md) with the plates an
end plate owns besides itself. Everything is built from the existing plate, weld and record
primitives: there is no component generator and no new geometry. The window is not part of
this slice, and no parity with the reference clip is claimed.

## Contract

| Record | Roles, in wire order | Meaning |
|---|---|---|
| `rib_v1` | `OWNER,PLATE,WELD` | One plate of a bound end plate that the owner drives, with the one fillet workshop weld that joins it to the end plate's beam. `OWNER` is an `end_plate_v1` record. |
| `end_plate_sides_v1` | `FIRST,SECOND` | The two end plates of one column, on opposite faces, declared the two sides of one joint. |

A rib is the haunch under the beam (a right triangle) or a stiffener plate (a rectangle). No
size lives on the record: the plate keeps its own contour, a right triangle or a rectangle
with its right angle at the plate origin, so its legs along the plate's X and Y are the length
and the depth. The caller places and orients the plate when it binds it.

```sh
beamcraft record-create --store "$store" --name H1 --kind rib_v1 \
    --scope "$owner,$haunch,$haunch_weld" --new-id "$rib" --op-id "$bind"
beamcraft edit-rib --store "$store" --target "$rib" --length 800 --depth 400 --op-id "$edit"
beamcraft record-create --store "$store" --name J1 --kind end_plate_sides_v1 \
    --scope "$owner,$owner2" --new-id "$sides" --op-id "$pair"
beamcraft edit-rib --store "$store" --target "$sides" --length 750 --op-id "$edit2"
beamcraft record-list --store "$store"
beamcraft inspect-elements --store "$store"
```

`edit-rib` rewrites the contour in one revision, which is one undo unit. A leg or the shape the
request does not name keeps the value each rib stores. The weld follows its contact line (A15)
and is written whole or not at all. Through a sides record the rib of each side takes the named
leg in the same revision; if either side cannot take it, nothing is written. A retry of an
accepted operation replays, and the same operation identity with another content is
`OP_ID_REUSE`.

The layer engine refuses every other write to a rib plate, its weld, its record, a sides
record and the end plate records a sides record names. An owner transaction may only rewrite
the contour and body of each edited rib and the line and solid of its weld. Labels and user
attributes stay independent.

## Change to the rule of issue 960

Issue 960 let one column host the drilling of one end plate. A column now hosts two, one per
face: the second end plate must sit on the face opposite the first. The layout edit of one side
rewrites the drilling host they share and keeps the holes of the other side. The face is read
from the model: the centres of the two plates, seen from the column axis and taken across it,
must point opposite ways. The same face again, a face at right angles and a plate centred on
the axis are refused with `INVALID_ARGUMENT`. The structural cap of two end plates per column
stays in the layer engine as the backstop. Both opposite joints, including their bolt groups,
must exist unbound before the first side is bound. Creating the second side's bolt group after
binding the first is refused with `DEPENDENCY_CONFLICT` (the column is driven by its owner).
A base plate ([issue 967](issue-967-base-plate-ownership.md))
is guarded apart and is not changed here.

## Supported, refused and outside

| Case | Answer |
|---|---|
| Haunch: a right triangle under the beam, welded to it | supported |
| Stiffener: a rectangle, welded to the beam | supported |
| Legs within the plate size cap, finite and positive | supported |
| Zero, negative, NaN or infinite leg; no leg and no shape; the stored values again | `INVALID_ARGUMENT`, nothing written |
| A contour the weld has no line on after the edit | `DEPENDENCY_CONFLICT`, nothing written |
| Plate with a hole, cut, corner treatment or bend; any other contour | refused at the binding and at the edit |
| The end plate as its own rib; a second rib of one end plate; another weld on the rib plate; a groove weld; a site weld; another assembly | refused |
| Plate that shares an instance definition | refused |
| Direct edit, move or delete of a rib plate, its weld or its record | `DEPENDENCY_CONFLICT` |
| Approved numbering over the joint | a fresh edit is refused; an accepted one still replays |

Outside this slice: a weld from the rib to the end plate, a flange plate on the haunch, bolt
rows along the haunch, stiffeners inside the column, diagonal stiffeners, the thickness of a
rib, adding or removing a stiffener through the owner, a check of the plate's orientation
against the beam, more than two sides, a detach, and the window with its typed worker request.
A second weld on a bound rib plate, to the end plate for example, is created by its own command
because it writes no rib; it makes the next owner edit of that rib refuse until it is deleted.
The [preview and apply of issue 964](issue-947-native-component-workflow.md) is the intended
place of the window side.

## Evidence

Recorded on 2026-12-31 on the developer machine, with `-j 4`:

- `cargo test -p beamcraft-commands --lib -- rib::`: 3 passed. They cover the two contours read
  back from a plate, every other contour refused, the argument rules of the edit, and the
  opposite-face rule for a vertical and a tilted axis (opposite faces, the same face, a face at
  right angles, a plate on the axis).
- `cargo test -p beamcraft-cli --test cli -- bolt_groups::ribs:: bolt_groups::end_plate::a_second_joint registry::the_reference_is_current writer_acceptance::every_registered writer_acceptance::every_rooted`:
  passed through the real binary. The rib test binds two end plates of one column on opposite
  faces, refuses the same face again, binds a haunch on each side, edits one rib through its
  record and both through a sides record, checks the contour read back from `inspect-elements`,
  that everything outside the edited ribs is unchanged, the refusals, replay, undo and redo,
  a layout edit beside the ribs, and the freeze after an approved numbering.
- `cargo clippy … --all-targets -- -D warnings` on the model, layer engine, steel, commands and
  CLI crates: clean. `cargo fmt --all`: applied.
- Not run on the machine: the `edit-rib` row of `writer_acceptance` (its nine lines were run by
  hand against the built binary and answered `rib_committed`), the whole suite, and the
  recorded gate, which runs on the hosted stand for the pull request.

A joint on a face at right angles cannot be drilled into the I-column of the fixture, so that
refusal is shown by the unit test of the rule and not through the binary. The dimensions of
the tests are synthetic and imply no design. The recovered historical sources under
`qa/issue-966-recovered/` are evidence of earlier work on other revisions; they are not tests
of any suite.
