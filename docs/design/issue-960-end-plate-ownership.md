# End plate ownership for #946 and #947

This design note separates the executable subset of [#960](https://github.com/axisrow/BeamCraft/issues/960)
from the decisions needed for a persistent connection. It changes no storage contract.
The [fork decision](../plan/decisions.md#q03-model-checks-automatic-geometry-versus-owner-decisions-2026-11-15)
and [H01 maintainer decision](https://github.com/Apibim-com/BeamCraft/issues/818)
defer parametric connections beyond MVP. [#856](https://github.com/axisrow/BeamCraft/issues/856)
requests template construction, including a beam splice. Even a successful template insertion
would still need an owner and a recomputation path for later edits.

## What can be edited today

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
between column and plate due to unresolved contact predicates. Eight bolts therefore
remain unverified, and this test makes no claim about twelve.

Neither an assembly ID nor the bolt group ID identifies a persistent end plate connection.
The existing [connection layer hooks](../../crates/steel/src/layer/connection.rs) encode welds
and bolt groups. There is no stored relation identifying which weld and plate an edit
may replace. Inferring ownership from contact, labels or shared assembly membership could
overwrite independently authored parts.

## Proposed first persistent slice, pending H01

Use one built-in steel definition for the orthogonal arrangement above. Keep both consumers
on the same engine operation. The UI can currently offer a bolt group edit only.

| Input | Meaning and boundary |
| --- | --- |
| column, beam | Distinct element IDs of straight I members. Resolve column outer flange and beam start plane from base geometry using [H01.3](https://github.com/Apibim-com/BeamCraft/issues/821). Require opposed faces, beam normal to flange, and gap equal to thickness. Refuse ambiguous sides, unsupported placement and missing inputs. |
| Plate and weld | Explicit positive finite width, height, thickness and fillet size in mm, pinned material, centred on beam start. Require contact. Initially fixed on update. |
| Drilling | Pinned fastener definition, two columns, positive finite gauge, first offset, ordered pitch list and search depth in mm. Station count equals one plus pitch count. Only gauge and pitch list editable initially. Apply existing bolt limits, fit, penetration and length checks. |
| Owner | One H01 connection element with immutable definition digest, algorithm version, role bindings and typed values. The operation ID identifies a request, independently of the connection element ID. |

Follow [H01.4](https://github.com/Apibim-com/BeamCraft/issues/822) for element identity.
Reconcile plate, workshop weld and group by owner and stable role key. Keep drilling under
the group, keyed by host ID, column side and station index. Growing appends keys and
shrinking drops surplus keys on each host. Preserve manual holes and other owners.
Keep edit provenance separate from persistent hole identity. This requires an agreed
record identity representation before changing A14.4. The workshop assembly remains
subject to assembly rules and must never be treated as wholly generated.

Evaluate inside the existing command draft before layer publication. Read the pinned
definition, base anchors and current owned set. Compute and validate all desired records,
derive the combined read/write footprint including affected hosts, and publish once.
Reject a cycle, an over-budget footprint or an unsolved fit before publication under the
proposed strict policy. Reuse accepted-operation replay and revision history. Re-evaluate
from stored inputs on verify and compare canonical outputs. A rename, reopen or library
change must never repin the definition.

[H01.1](https://github.com/Apibim-com/BeamCraft/issues/819) must settle F04/F10 attributes,
footprint groups, driven edits and detach, failure policy, approved numbering and workshop
assembly changes. [H01.6](https://github.com/Apibim-com/BeamCraft/issues/824) proposes a
shear tab first. Scheduling an end plate needs explicit scope agreement. This slice needs
neither [user formulas](https://github.com/Apibim-com/BeamCraft/issues/825) nor
[bulk or window operations](https://github.com/Apibim-com/BeamCraft/issues/826).

For independent acceptance, repeat the fixture through create and update of the actual
connection. Compare owner and surviving role IDs across growth, shrink, retry, history and
reopen. Add a manual hole and unrelated assembly as preservation witnesses. Exercise a
driven edit and an impossible fit and compare head and records before and after each.
The current fixture cannot certify these component-level properties.
