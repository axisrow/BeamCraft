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
| Menu → Catalogs, Editors and the selection strip | [Menu routing](../../apps/beamcraft-ui/src/app/workbench.rs) leaves Component catalog and Custom component editor disabled. [Select components](../../apps/beamcraft-ui/src/app/switches.rs) has no selection class. | The search list has individual modelling tools. There is no component definition picker or typed component operation in the [worker](../../crates/commands/src/worker.rs). |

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
[Assembly picking](https://github.com/Apibim-com/BeamCraft/pull/977) was still under
review. An assembly's main part does not determine a component's input roles.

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
