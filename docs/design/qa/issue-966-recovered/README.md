# BeamCraft #966 · Refs #947 · PARTIAL

Fork master b1079d72db1b3f273862469e5c2d833146ef9318. Native UI built from that revision. CLI, worker and original synthetic workspace from dc361cb910d7aa9c662d0330d943d863ed172e35. The diff touches only the UI bolt editor and design note. #954 merged. #970 covers the bolt drill cycle for #960. No overlap with #965.

## Reproduction

In a Linux checkout with Python 3.10+, Pillow, Xvfb, xauth and working Vulkan, set QA to the absolute extracted directory. Run from the checkout root.

```sh
cargo build --locked -p beamcraft-cli -p beamcraft-ui -p beamcraft-usd-worker
python3 "$QA/test_966.py"
target/debug/beamcraft-ui --workspace "$QA/baseline/work" --config-dir "$QA/config"
```

The two tests each copy the real workspace. One checks CLI geometry and ownership. The other runs --window-shot, compares the manifest digest before and after, and checks for rendered steel against the empty viewport on Linux dark theme at the specified Xvfb size. Inspect native-master.png to confirm the shape. This smoke test cannot establish component editing. fixture.py regenerates the workspace using existing CLI commands and prints its directory. No screenshots of third-party software are included.

## Fixed control geometry in mm

All IDs begin 019a7bf0-0000-7000-8000-000000946. Synthetic role names here describe the fixture only.

* 101 column I 300×220, web 12, flange 15. Axis (0,0,0) to (0,0,1000). Near face y=150.
* 102 beam I 180×100, web 8, flange 12. Axis (0,162,500) to (0,1000,500). Lower flange underside z=410.
* 103 EP1 spans x=−90..90, y=150..162, z=350..650. Local U=X+90, V=Z−350. W1 104 joins beam to plate over 744 mm and creates the workshop assembly.
* BG1 105 owns four holes per host 101 and 103, radius 6.75 at (U,V) ∈ {25,155} × {40,260}. Beam has no holes. No record binds the assembly to a component. Never infer ownership from matching placement, assembly or ID prefix.

## Proposed acceptance fields pending the engine contract

Only source cues are owner-supplied video 2 timestamps. The connector reported 9,931,195 bytes. Local transfer failed with proxy HTTP 403. No independent SHA, ffprobe, frame, label or unit verification. The names and numeric test inputs below are proposed QA values, subject to engine admission. They are not observed settings or an API.

| Cue | Role and measurement | Positive test when supplied |
|---|---|---|
| 00:30 | beam.start, end_plate.beam_face, generated haunch. Proposed depth_mm measured down from beam underside at plate and length_mm along +Y from plate face. | If the owner confirms those anchors, on an accepted variant change depth 30→40 with length 200 fixed. Check underside z=380→370 at y=162. Separately increase length 200→250 at fixed depth and measure end station y=362→412. Verify actual owned solid geometry and declared dependent welds. |
| 00:35–00:45 | Owner resolves host, station, orientation, side and generated stiffener ID. Proposed enabled boolean and thickness_mm. | Add one accepted stiffener then change thickness 8→10. Measure normal separation of actual broad faces. Validate output set, host contact and weld ownership. Host and allowable bounds must come from the engine. |
| 00:50 | Owner returns side IDs A/B, coupling rule, local frames, editable axis and parameter. | For an admitted linked pair drag A by +10 mm in its local direction. Check both actual positions against the declared transform in one revision. Do not infer reflection or equal world deltas. Unlinked control, if supported, must leave B unchanged. |

Each positive case requires revision-pinned inspection by picked output, stable component ID, definition digest, role map, typed field bounds and units, owned outputs and one atomic edit. Check cancelled and invalid drafts leave head and objects unchanged. Confirm one Apply, stable unrelated geometry, green check-model, native Undo/Redo and reopen equality, then independent native QA. Do not synthesize paired edits.

## Reuse and exclusions

* create-plate and update-element edit standalone geometry. create-weld, update-weld and welds provide contact joins and coverage. WeldSide::Both and PlateSide have no component coupling semantics.
* create-bolt-group, update-bolt-group and bolts drive owned holes. run-script --atomic-base commits a batch without creating persistent role bindings. update-connection updates a coordination source pin.
* Reuse the native inspector draft and Apply/Cancel lifecycle in apps/beamcraft-ui/src/app/bolt_panel.rs once a typed worker operation exists. No local shape generator or plate-route changes.
* Upstream design references at https://github.com/Apibim-com/BeamCraft/issues/ — 818 dependency architecture, 821 semantic anchors, 824 built-in shear-tab ownership pattern, 825 pinned definition and units, 826 UI and detach. These are open specifications. The shear-tab example cannot supply a haunch command.
* Release gate for https://github.com/axisrow/BeamCraft/issues/966 — #960 supplies authoritative owner lookup and edit, #961 supplies an admitted variant with measurable outputs. The existing fixture stays the unowned control.
