# Choosing the parts of a steel component

An engineer who has already selected the right parts should be able to check their roles,
correct one value and see what the model actually saved. The first question is whether the
engineer has to pick those parts again. This is a proposal for
[fork issue 947](https://github.com/axisrow/BeamCraft/issues/947).

## Evidence needed before choosing the interaction

The only reference for this issue is the owner's video 2. Its bytes were unavailable for
review. There are no observed actions, timestamps or timings from that clip yet. The manual
joint below exercises the current window independently. It cannot establish how the reference
behaves or whether the proposed change saves time.

On authorized access, verify that the original plays and record its duration and time base.
For each visible step record the start and end on the media clock (`mm:ss.mmm` to the
precision of the source frames), the prior selection and
view, the control and gesture, the entered value and unit, the visible response, and the
resulting selection or output. Keep inferred intent separate. Mark cuts, obscured values
and unseen commits unknown. Map each step to a supported operation below or a specific gap.
If selection is already efficient or the clip shows another task, replace the proposal with
one supported improvement that addresses the observed friction. Keep third-party imagery
private under [the asset rules](../../AGENTS.md). Use only authorized evidence in the issue.

## What ships at the inspected revisions

The [fork](https://github.com/axisrow/BeamCraft/tree/cb9de09318886140cc9b90910af951d36698b224)
contains [upstream](https://github.com/Apibim-com/BeamCraft/tree/d0ccd153fc657c414d2c8d41c35a45c1067db770).
The UI diff between these revisions only changes issue references in comments.

| Native path | What the code does | Boundary |
|---|---|---|
| Steel ribbon or Ctrl+K → Weld | [Weld panel](../../apps/beamcraft-ui/src/app/weld_panel.rs) picks main then secondary. For an automatic line the second pick submits immediately. The selected weld has its own Apply action. | The [worker client](../../crates/commands/src/worker/weld.rs) exposes `create_weld_at`, `update_weld_at` and `welds_at`. CLI equivalents are `create-weld`, `update-weld` and `welds`. A workshop weld can also create an assembly. |
| Steel → Bolts or Bolt holes | [Bolt panel](../../apps/beamcraft-ui/src/app/bolt_panel.rs) takes the parts, Enter or middle click, then two points. It already draws a placement draft. | [Worker](../../crates/commands/src/worker/bolt.rs) exposes `bolt_groups_at` and `edit_bolt_group_at` for `bolts`, `create-bolt-group` and `update-bolt-group`. A group can own holes. |
| Menu → Catalogs, Editors and the selection strip | [Menu routing](../../apps/beamcraft-ui/src/app/workbench.rs) leaves Custom component editor disabled. [Component catalog](../../apps/beamcraft-ui/src/app/end_plates.rs) lists the saved end plate owners and edits the two values their owner takes, as described under [The shipped end plate owner edit](#the-shipped-end-plate-owner-edit). [Select components](../../apps/beamcraft-ui/src/app/switches.rs) has no selection class. | The [worker](../../crates/commands/src/worker/end_plate.rs) exposes `end_plates_at`, `end_plate_preview_at` and `edit_end_plate_at` for the built-in `end_plate_v1` record of [#960](issue-960-end-plate-ownership.md). There is no component definition picker: a joint is still created by the CLI's explicit commands. |

Two names can lead to incorrect wiring.

* [Connection picking](../../apps/beamcraft-ui/src/app.rs) uses weld and bolt listings to
  distinguish `ElementKind::Connection`. An unclassified connection currently falls back to
  a bolt group. A component needs an explicit discriminator and an authoritative owner
  lookup. Neither a mesh hit nor a `CON_` prefix establishes ownership.
* [`update-connection`](../../apps/beamcraft-cli/COMMANDS.md#update-connection) already
  advances a coordination link to a source project revision. Never send steel parameters to
  it. The steel operation needs an unambiguous command contract from the engine work.

The merged [hand-built joints](https://github.com/Apibim-com/BeamCraft/pull/885),
[worker integration](https://github.com/Apibim-com/BeamCraft/pull/941),
[bolt groups](https://github.com/Apibim-com/BeamCraft/pull/958) and
[weld editing](https://github.com/Apibim-com/BeamCraft/pull/972) cover the manual paths.
The [levels tool](https://github.com/Apibim-com/BeamCraft/pull/873) matches positions
when a level moves. It supplies no persistent component binding.
[Assembly picking](https://github.com/Apibim-com/BeamCraft/pull/977) was merged.
An assembly's main part does not determine a component's input roles.

## Proposed first interaction, conditional on the trace

For **one** supported definition, reuse an unambiguous selection in the active model view.
Keep working through the native [window](../architecture.md#the-window), with one inspector,
the existing command search and the usual selection, busy and read-only checks.

1. On entry, match the exact selected identities against the definition's declared roles on
   the displayed snapshot. For the [proposed shear tab](https://github.com/Apibim-com/BeamCraft/issues/824),
   a single eligible column and a single eligible beam would fill their respective rows in
   either pick order. Never silently choose from extra parts, accept a hidden or foreign part,
   or infer a role from a screen position. If the match is ambiguous, ask for the missing
   role explicitly and leave the original selection intact.
2. Show each role with its part name and a short identity for disambiguation. Highlight the
   corresponding part on focus. Support replacing one row by picking in the active view,
   including Tab and Shift+Tab over overlapping hits. Offer the same eligible choices through
   a keyboard-focusable list. Preserve pan, orbit, wheel zoom and text-field focus.
3. Show only declared parameters with their units and supplied values. For the shear-tab
   proposal these are plate thickness, edge distance and gap in mm. Never invent defaults,
   derive anchors, solve a joint or compute bolt counts in the window. Keep Apply and Cancel
   visible while the inspector scrolls. A highlight identifies an input, never a solved body.
4. Before submission, Cancel or Esc discards the draft with no write and restores the prior
   valid selection. A local syntax error focuses its field. A changed snapshot invalidates
   the match and requires revalidation. Avoid firing shortcuts while typing.
5. Apply submits once. Show progress and block duplicate submission. A refusal keeps valid
   roles and typed values, identifies the offending field or role when supplied, and displays
   the worker's reason. An interrupted write has unknown outcome. Re-read the verified head
   before offering another action. Never claim rollback or retry automatically.
6. After acknowledgement, refresh the matching revision without moving the camera. Select
   the returned component and show its verified properties and outputs. Discard old read
   replies. If the model has moved again, report that and reload the current state.

### Data required from the engine

These are requirements for a typed interface, **not available commands**. The
[independent engine issue](https://github.com/axisrow/BeamCraft/issues/946) owns its
actual scope. If it delivers only a manual operation, use only that operation's roles,
semantics and name. Do not synthesize a component by chaining independent writes.

| Operation | Input | Required result |
|---|---|---|
| Read eligible definition and inputs | Store, displayed revision, candidate element IDs | Matching revision, pinned definition identity and version, named roles with allowed kinds and cardinality, eligible IDs, typed fields with units, limits and any supplied defaults |
| Inspect a placement | Store, revision, component ID or picked output ID | Explicit owner and kind, role-to-ID map, pinned definition, stored values, owned IDs by role and only statuses the engine supplies |
| Apply one placement or edit | Store and actor, expected revision, definition pin, named role IDs and typed values, existing component ID for an edit | Confirmed component ID, committed revision and replay indication. Re-read outputs at that revision. A known refusal supplies the stable code, reason and affected identity or field if available, with no partial write. |

[H01](https://github.com/Apibim-com/BeamCraft/issues/818) is deferred under the
[MVP decision](../../ROADMAP.md#deferred-until-after-the-mvp). The built-in generator
depends on anchors, ownership and unresolved failure, numbering and assembly decisions.
[Definition files](https://github.com/Apibim-com/BeamCraft/issues/825) depend on the
generator and an owner decision. [H01.8](https://github.com/Apibim-com/BeamCraft/issues/826)
requires both slices and the native window. A real engine API, CLI command **and**
end-to-end test must precede the corresponding UI. Verify a matching typed worker call
as well. The window cannot launch a CLI subprocess. Bulk changes, repin, cascade, detach,
new status policies and a second rendering or undo path are outside this proposal.

## Run the existing manual joint

From the repository root in a graphical session, use the same synthetic geometry as
`the_weld_tool_makes_and_edits_the_welds_the_commands_make` in the
[window tests](../../apps/beamcraft-ui/src/app.rs). This Bash example uses a fresh store.
The two plates have no material assigned. This fixture checks interaction and revision
behaviour only. It is unsuitable for fabrication or model-quality acceptance.

```bash
set -eu
cargo build --locked -p beamcraft-ui -p beamcraft-cli -p beamcraft-usd-worker
demo=$(mktemp -d)
export BEAMCRAFT_CONFIG_DIR="$demo/config"
store="$demo/joint"
mkdir "$store" "$BEAMCRAFT_CONFIG_DIR"
target/debug/beamcraft create-plate --store "$store" --name Base \
  --width 1000 --length 500 --thickness 10 --translation 0,0,0
target/debug/beamcraft create-plate --store "$store" --name Rib \
  --width 10 --length 500 --thickness 200 --translation 495,0,10
inspect_joint() {
  target/debug/beamcraft open-revision --store "$store"
  printf '\n'
  target/debug/beamcraft welds --store "$store"
  printf '\n'
  target/debug/beamcraft assemblies --store "$store"
  printf '\n'
}
inspect_joint
target/debug/beamcraft-ui --store "$store" &
joint_window=$!
```

Run `inspect_joint` in the same shell after each settled action without closing the window.
Compare the revision and the two listings. Close the window and run `wait "$joint_window"`
when finished.

* **Cancel.** Steel → Weld, pick Base (the flat plate) and click Cancel. Expect the same
  head and empty listings. The current [part label](../../apps/beamcraft-ui/src/app/bolt_panel.rs)
  shows the kind and last six ID characters. Both parts say Plate, so watch the cyan outline.
* **Invalid size.** In Weld, set Size, mm to `0` and pick Base then Rib. Expect a refusal,
  the main part retained and no new revision. Correct the size to `6` and pick Rib again.
* **Success.** With the default fillet, workshop and all contacts, expect one weld on the
  selected pair (two 500 mm runs) and one assembly in a single new revision. From a fresh start with Steel
  visible and defaults intact, the clean path is three clicks including the tool.
* **Duplicate.** Try the same pair again. Expect a refusal and the same revision, weld and
  assembly. Undo the successful gesture once and check that both listings are empty.

## Acceptance for the eventual change

* Exercise the native entry point on an equivalent synthetic fixture. Test empty, reversed,
  ambiguous, hidden, duplicate and stale selections, invalid units and non-finite numbers.
  Check keyboard and pointer paths, focus, cancellation, recovery, rapid double Apply,
  read-only sources, lost acknowledgement and a concurrent refresh. Compare the verified
  result with the CLI fixture and check undo and redo against its contract.
* Measure from the same starting selection and visible controls to the first verified
  result. Count each click, drag, shortcut and completed field edit once. Count setup and
  recovery separately, including any preselection the user had to make. Record elapsed
  time for each comparable run and the median of three local runs. Do not time through a
  cut in the reference. If the outcomes differ, report the comparison as unavailable.
* The proposed target is at least one fewer repeated pick with no extra setup, no lost
  field values after a correctable refusal and identical verified output. Record actual
  deltas against video 2 and the unmodified app. Check the ribbon, selection strip, inspector
  and navigation at narrow and normal widths in both themes. Save authorized native captures,
  exact SHA, fixture, commands and recorded test report. Walk through the live result with
  the owner before claiming acceptance.

## The shipped bolt layout editor

One slice of this issue ships now: editing an existing bolt group's layout in the native
window (the rows-and-columns counts, not creation). The text below was written for that
implementation; it records what the shipped editor does and how to reproduce its result.

### Interaction and command boundary

1. In Select, pick one existing group. The [inspector](../../apps/beamcraft-ui/src/app/bolt_panel.rs)
   loads the matching record from the [worker](../../crates/commands/src/worker/bolt.rs)
   through `bolt_groups_at` (CLI `bolts`). Keep the name, main and secondary identities,
   points and fastener available. Move Spacing next to Group on the edit form.
2. In explicit distance mode, Columns (X) follows Point 1 towards Point 2. Rows (Y)
   spans the transverse direction. Each count is one plus the number of intervals.
   **+** repeats one equal interval. **−** removes one. Tab or Shift+Tab moves focus
   and Space activates the focused button. Empty or zero means one position. Enter
   the first interval explicitly. Unequal intervals stay editable as lists. Only
   uniform positive finite steps within the model bound can repeat. Additions stop
   at 512 positions. Use stored precision for untouched values. Creation, holes-only,
   multi-selection, pitch and offset-end retain their own controls.
3. The count describes the saved or draft distance lists. It cannot certify that a
   fastener fits. The existing `bolt_draft` calls `preview_row` and computes candidate
   holes and warnings. Preview limits still apply. Never infer a saved value from
   the drawing. Cancel discards the form, including a failed draft, without a write.
4. Apply requires the same selected target, loaded listing, form and properties revision,
   a changed form, an idle editor and a writable model. Cancel restores the displayed group
   and disables Apply again. This is a local snapshot guard. The existing
   `EditBoltGroup` request has no additional expected-revision argument. Submit one
   `BoltEdit::Update` with the group's ID, `BoltSpacing::Spacings` and `row_spacings_mm`
   through `edit_bolt_group_at` (CLI `update-bolt-group`). A layout edit keeps the pin.
   While running, show progress and prevent resubmission. On refusal show the engine
   message and retain editable values. On success read the model again.

### Reproduce the supported case

From the repository root with the normal native runtime configured, use absolute store
paths. These dimensions are synthetic. The recorded values are unknown.

```sh
set -eu
cargo build --locked -p beamcraft-ui -p beamcraft-cli -p beamcraft-usd-worker
bc="$PWD/target/debug/beamcraft"
ui="$PWD/target/debug/beamcraft-ui"
lab=$(mktemp -d)
mkdir "$lab/joint"
a=019a7bf0-0000-7000-8000-00000094700a
b=019a7bf0-0000-7000-8000-00000094700b
g=019a7bf0-0000-7000-8000-00000094700c
"$bc" create-plate --store "$lab/joint" --width 560 --length 320 --thickness 10 \
  --translation 0,0,0 --name Support --new-id "$a"
"$bc" create-plate --store "$lab/joint" --width 560 --length 320 --thickness 10 \
  --translation 0,0,10 --name Cover --new-id "$b"
"$bc" create-bolt-group --store "$lab/joint" --name G1 --new-id "$g" --parts "$a,$b" \
  --fastener-library "$PWD/assets/libraries/synthetic-fasteners.usda" \
  --designation SYN-BOLT-12x50 --point1 80,160,0 --point2 480,160,0 \
  --plane-normal 0,0,1 --offset-start 80 --spacings 120 --row-spacings 80 \
  --washer-under-head true --washer-under-nut true --hole-mode generate
cp -R "$lab/joint" "$lab/control"
cp -R "$lab/joint" "$lab/expected"
"$bc" update-bolt-group --store "$lab/expected" --target "$g" \
  --spacings 120,120 --row-spacings 80,80
"$ui" --store "$lab/joint"
```

Use the original window on the control copy for the baseline. Pick G1, scroll to Spacing, enter
`2*120` in X and `2*80` in Y and apply. On a fresh copy in the changed window, pick
G1, click **+** once on each axis and apply. In both cases compare
`open-revision`, `bolts` and `inspect-elements` for each store against the independent
CLI result. Distinct operations have distinct IDs.

| Model feature | Before | After one Apply |
|---|---|---|
| Revision sequence | 3 | 4 |
| G1, spacing X/Y in mm | 2 × 2, 120 / 80 | 3 × 3, 120 / 80 |
| Centre X in mm | 160, 280 | 160, 280, 400 |
| Centre Y in mm | 120, 200 | 80, 160, 240 |
| Generated round holes per plate | 4 | 9 |

Require identical group records, plate IDs, hole ownership, ordinals, contours and plate
mesh digests. Check Cancel on a valid draft and Apply on an overlapping 3 mm X interval
on a fresh copy. Both must keep the original revision and records. Correct the input and
apply. Verify Undo, Redo and a fresh process reopening the store. Check keyboard operation
and surrounding view navigation. Record the two native runs with the same camera and
input pacing. Count each target selection, continuous scroll, field focus, field edit,
step or Apply as one action. Report edit time separately from reload and verification.
Keep measurements relative to the two BeamCraft builds until the source comparison is possible.

## The shipped end plate owner edit

A second slice of this issue ships: editing the drilling of a saved end plate through its
owner, in the native window, with the engine's solve shown before anything is written. It
uses the one built-in record of [#960](issue-960-end-plate-ownership.md). Creating a
component from selected roles, plate dimensions, haunches, stiffeners and base plates are not
part of it: the engine has no operation for them.

### Interaction and command boundary

1. Open Menu → Catalogs → Component catalog, or Ctrl+K → component → Enter. With no
   selection the dialog lists every saved owner by name and identity. With selected roles,
   every picked identity must belong to one owner; an ambiguous or extra selection is refused
   with the engine's code.
2. With one owner on display the form holds the two values the owner edit takes, filled from
   the stored record: the longitudinal station intervals in detailer notation and the single
   gauge in millimetres. The intervals field takes the keyboard focus. A field that still
   shows the stored text keeps the stored number at full precision.
3. Preview, or Enter in either field, sends both values to the isolated worker. The worker
   runs the owner resolution, the role-state check, the placement and the hole decisions that
   `update-bolt-group --target <owner>` commits with, against the displayed revision, and
   writes nothing. The dialog shows the station count, the expanded intervals, the holes per
   host, the bolt length and the plate with the solved hole polygons. A refusal keeps the
   typed values and shows its code. Editing a field drops the answer.
4. Apply is enabled only when the values the engine just solved differ from the stored
   layout: an unchanged edit would write a revision that alters nothing but the hole
   identities. It submits them once as one owner edit, shows progress, and the dialog stays
   open, with its other controls held, until the owner is read back from the revision it made.
   When the reload shows another revision instead, the owner is read from that one and the note
   says so; after a failed reload nothing is read and the catalog reports the mismatch. A
   refusal keeps the form. A lost acknowledgement reloads the model and says so; nothing is
   claimed about the outcome. The store watcher reloads the window for the catalog's own
   commit as well, before its acknowledgement is polled and after the owner was read again, so
   a reload in flight is never a changed model: only another revision landing on screen is,
   and until then Preview and Apply stay closed.
5. Cancel or Esc closes the dialog without a write. While the dialog's own write runs it does
   not close.

### What is not claimed

The solve is not a reservation: the commit decides again on its own base. The window does not
create a joint, move a plate edge or change anything but the two values. The real-CLI
regression `an_owner_edit_previews_the_drilling_it_commits` in
[bolt_groups/end_plate.rs](../../apps/beamcraft-cli/tests/bolt_groups/end_plate.rs) checks the
worker contract: the solved polygons equal the committed ones, refusals write nothing, one
undo unit returns the bound model. Native acceptance on the three platforms is recorded in the
issue, not here.
