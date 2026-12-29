# Change the bolt layout of an existing joint

Select a bolt of an existing group. Check the group name and the two parts, add a column
and a row, then inspect the proposed holes. **Apply** saves the group and its holes together.
**Cancel** restores the selected group's values. This covers one part of
[fork issue 947](https://github.com/axisrow/BeamCraft/issues/947). A whole joint still
needs an editable component definition and an engine that owns its outputs.

## What the reference establishes

The timings below are approximate positions in the owner's second recording (93.45 s).
They come from the reviewer's sampling at roughly four-second intervals. The development
environment could read metadata only. The notes do not establish the exact pointer path,
units, numeric inputs, intermediate frames, camera, commit points or elapsed work time.
Cuts make the playback duration unsuitable for benchmarking. No other clip was used.

| Media time | Reported action | BeamCraft counterpart and gap |
|---|---|---|
| 00:06 | Check clashes | The bolt preview can flag overlapping holes. This is a local warning. A general joint clash check remains open. |
| 00:10 | Pick a connection type | Individual steel tools are available. Component catalog and Custom component editor are disabled in the [workbench](../../apps/beamcraft-ui/src/app/workbench.rs). |
| 00:14–00:18 | Drag a plate and enter a size | Ordinary plates have contour editing. A driven plate needs parameter bounds, role resolution and regeneration. |
| 00:22–00:26 | Add bolts or change their size, rows, columns and spacing | **Selected slice.** Change two counts on an existing group while preserving its spacing and fastener. The size chooser and repinning already exist. The original values and gesture sequence are unknown. |
| 00:30 | Change haunch dimensions | No typed haunch operation for a joint. |
| 00:34–00:46 | Add and edit stiffeners | A standalone plate has no stiffener role or joint owner. |
| 00:50 | Change both sides together | Missing paired constraints and one verified update for both sides. |
| 00:54–00:58 | Look inside and edit from other views | Navigation, views and clipping are general model tools. No component-specific interior editing mode. |
| 01:02–01:14 | Change a base plate and anchors | No joint operation links a base plate to a support and its anchors. An ordinary bolt is insufficient. |
| 01:18–01:26 | Open and edit a joint from the frame | A picked group can be reopened and edited. Resolving an arbitrary output back to its joint remains open. |

There is no reliable evidence for additional milestones in the unsampled intervals.
On authorized frame review, record the selection, gesture, value and unit, camera, visible
response and result of each step. Mark cuts and occluded fields. Compare role identities,
spacing, centres and owned holes before comparing interaction costs. Only compare projected
geometry after verifying a common camera, scale and coordinate system. Keep commercial
frames private under the [asset rules](../../AGENTS.md).

## Existing operations and limits

The [fork base](https://github.com/axisrow/BeamCraft/tree/7e53959a575db42d19173a97e0e95f9696bb696f)
and [reviewed upstream](https://github.com/Apibim-com/BeamCraft/tree/f50ee1e3d449a5b419461ed60a2798920841b51a)
both support [manual joints](https://github.com/Apibim-com/BeamCraft/pull/885),
[worker commands](https://github.com/Apibim-com/BeamCraft/pull/941),
[bolt groups](https://github.com/Apibim-com/BeamCraft/pull/958) and
[weld editing](https://github.com/Apibim-com/BeamCraft/pull/972).
Upstream merged [assembly picking](https://github.com/Apibim-com/BeamCraft/pull/977)
and [assembly and movement tools](https://github.com/Apibim-com/BeamCraft/pull/979).
An assembly's main part does not determine a component's input roles.
[Select components](../../apps/beamcraft-ui/src/app/switches.rs) lacks a selection
class. A connection mesh hit alone cannot establish a component owner.
The CLI's [update-connection](../../apps/beamcraft-cli/COMMANDS.md#update-connection)
advances a coordination link to a project revision.

[H01](https://github.com/Apibim-com/BeamCraft/issues/818) and
[H01.8](https://github.com/Apibim-com/BeamCraft/issues/826) are deferred to M6.
[H01.6](https://github.com/Apibim-com/BeamCraft/issues/824) and
[H01.7](https://github.com/Apibim-com/BeamCraft/issues/825) precede H01.8.
The engine API, CLI and an end-to-end test must exist before component UI work.
The [parallel fork issue](https://github.com/axisrow/BeamCraft/issues/946) owns its
engine/CLI scope. A tested bolt command alone does not provide the H01 interface.

## Interaction and command boundary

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

### Missing interface for joint editing

This is a prerequisite for future integration, with no new protocol in this change.

* Resolve a hit plus a model revision to a typed owner, immutable definition digest,
  role-to-element IDs, owned output IDs, parameter values with units and allowed ranges,
  and engine status. Ambiguous, foreign or stale selections must be identified.
* Preview a typed patch against that owner and expected revision without writing. Return
  the affected output identities, solved feature coordinates and dimensions, warnings and
  field errors. A missing solver or failure must leave the saved model visible.
* Apply the same validated patch once. Return the resulting revision, owner and changed
  outputs, or a refusal identifying the field, role or stale revision. A refused change
  must publish nothing. A successful change must be one undo unit and survive reopen.
  Verify those behaviours through engine and CLI tests before enabling dependent controls.

## Reproduce the supported case

From the repository root with the normal native runtime configured, use absolute store
paths. These dimensions are synthetic. The recorded values are unknown.

```sh
set -eu
cargo build --locked -p beamcraft-ui -p beamcraft-cli -p beamcraft-usd-worker
bc="$PWD/target/debug/beamcraft"
ui="$PWD/target/debug/beamcraft-ui"
lab=$(mktemp -d)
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
