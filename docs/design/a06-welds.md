# A06 minimal weld

Date: 2026-10-18. Status: **experimental vertical slice; A06 acceptance is limited as listed below.**
Branch `feat/a06-weld`, based on `origin/master` `7b1f2bf` (A01 and C01 merged).

Plan row: A06 / M, depends on A01 and P03. Result: relationships and properties of a supported
weld without promising full solid geometry. Acceptance: API/CLI end to end; workshop/site and the
side are authored explicitly; BC-WELD coverage is limited and listed.

## Amendment: a workshop weld builds an assembly (A06.2)

Slice A06.2 implements `docs/contracts/f04-weld-assembly-amendment-draft-v0.1.md` (the draft stays
a draft until the owner accepts it). `CreateWeld` carries one optional argument `assemble`:
`auto` (the default) or `off`; CLI `create-weld ... [--assemble auto|off]`. A workshop weld under
`auto` joins its two parts into one assembly in the same transaction, the same revision and the
same undo unit as the weld:

| State before | Result |
|--------------|--------|
| Neither part is in an assembly | A new assembly is created: named after the main part's label, the first part as its main part, both parts attached |
| The first part is in an assembly | The second part is attached to that assembly; the main part does not change |
| Both parts are in the same assembly | Only the weld is created |
| The second part is in an assembly and the first is not, or the parts are in two different assemblies | `DEPENDENCY_CONFLICT` (`DV-REL-004`); nothing is created |
| `location = site`, or `assemble = off` | Only the weld is created |

The engine decision is `steel::engine::weld::Parts::plan`: the adapter reads the kinds,
membership and labels of the model into `Parts`, and the decision returns the whole command's
`WeldPlan` — the footprint of the weld and of the assembly step together, and the step to author
(`AssemblyWork::Create` with the derived assembly identity and the main part's label, or
`AssemblyWork::Join`). The assembly identity is derived from the operation id (slot
`assembly_id/0`), so a verbatim retry names the same assembly and replays. The footprint composes
`for_weld` with `for_create`, two `for_part_of` and `for_main_part` (create), or with the attach
engine's footprint (join), so a concurrent change of a part's membership or of the chain above
the assembly conflicts as for any attach. The join step also unions a membership read of the
main part, and the weld-only step (both parts already in one assembly, workshop, `auto`) unions
a membership read of both parts: the decision reads the assemblies it relies on even when it
writes none, so a concurrent attach or detach of a named part conflicts instead of joining or
welding a stale state (the amendment's negative case 3). A site weld and `--assemble off` keep
the bare weld footprint. The layer engine's same-batch rule now admits a `MainPart` change on
an assembly created in the same batch; the candidate snapshot re-validates the records as a
whole.

Deleting a workshop weld takes the parts it alone joined to the main part out of the assembly in the
same revision (`Parts::unweld`); the contract has the rule. A refused
assembly step refuses the whole command and writes nothing. Welding a finished sub-assembly to a
main part stays refused (the draft's open question O-W1); nested assemblies are A16.

## What is implemented

```text
beamcraft create-weld --store ROOT --name TEXT --main PART_UUID --secondary PART_UUID --size MM|full
                      --location workshop|site --side arrow|other|both [--type TYPE and the groove, see A15]
                      [--new-id UUID] [--op-id UUID ...]
beamcraft welds --store ROOT
```

| Area | What exists |
|---|---|
| `beamcraft_model::command` | `WeldType` (`fillet`), `WeldLocation` (`workshop`, `site`), `WeldSide` (`arrow`, `other`, `both`), `WeldSpec` and `CreateWeld { new_id, name, main_id, secondary_id, weld }`: label, two distinct parts, a weld that is not one of its parts, a finite size in `(0, 1000]` mm (`WELD_SIZE_CAP_MM`); versioned content fingerprint. |
| `beamcraft_engine::weld` | `Parts` (element kinds of a model) decides `CreateWeld`: free identity, both parts exist and are plates, beams or columns; returns the footprint. |
| `beamcraft_engine::footprint` | `Footprint::for_weld(id, [main, secondary])`: writes what a create writes for the weld, reads each part's lifecycle. No part is written. |
| `beamcraft_layer_engine::authored` | `Shape::Weld(Weld)`: an element of kind `connection`, model kind `component`, the four `steel:weld:*` properties and one explicit, ordered `bim:connects` relationship (main part first); no material, no `Geometry`, identity placement. The structural validator adds rule `A06-V01`. The mapping descriptor gains three lines; layers pinned to the A01 descriptor and the earlier ones stay accepted. |
| `beamcraft_commands::weld` | `create_weld` and `welds`: replay by `op_id`, `OP_ID_REUSE`, `DUPLICATE_ID`, `NOT_FOUND`; the layer engine's observed writes are checked against the footprint; commit through U06/U07 with the strict verifier. `delete-element` deletes a weld; `copy-element` refuses one. |

## Decisions

- **No new kind.** The domain vocabulary registry is closed (section 2.1); adding `weld` would need
  a new vocabulary version. The reserved `connection` kind (steel) already requires one
  `connects` record with 2 to 1024 targets and leaves welds undefined, so A06 implements that kind,
  restricted to a weld. The weld properties are additive optional attributes (section 4.6).
- **Two parts, ordered.** A weld connects exactly two distinct parts (`DV-REL-004` within the
  vocabulary's 2..1024, `DV-REL-006`, `DV-REL-007`). The first target is the main part, the second
  the part welded to it; the order is stored in the relationship's explicit target list and is
  significant, so swapping the parts is a different command (and fingerprint).
- **Targets are parts.** The vocabulary also allows an `assembly` target for `connects`; a weld
  joins parts, so an assembly target is refused as unsupported (`UNSUPPORTED_GEOMETRY` from the
  command, `UNSUPPORTED_PROPERTY` from loaded content), never accepted with a guessed meaning.
- **Explicit properties.** Size, location and side have no default; omitting one is
  `INVALID_ARGUMENT`. The type defaults to `fillet`; the groove types are in [A15](a15-weld-geometry.md), and any other type
  is `UNSUPPORTED_GEOMETRY`. Tokens are stored exactly (`steel:weld:type`, `steel:weld:location`,
  `steel:weld:side` as `token`, `steel:weld:sizeMm` as `double`).
- **A body only with a line.** A weld has no material. Without a line it has no derived mesh, a
  `Geometry` mesh under it is refused, authored or loaded, and the view does not draw it; a line
  adds the solid ([A15](a15-weld-geometry.md)). Its placement is the identity.
- **The record lives with the weld** (vocabulary section 5.2). Creating a weld writes only the
  weld; the parts are read (lifecycle), so a concurrent delete of a part conflicts with it.
  Deleting a welded part is `DEPENDENCY_CONFLICT` while the weld connects it (`DV-REL-009`, through
  the P08 incoming-link index); deleting the weld removes its own record. Copying a weld is
  `DEPENDENCY_CONFLICT` (`DV-REL-011`); copying a welded part is allowed and leaves the weld on the
  original.
- **Replay is bound to the operation's own revision.** The host ledger proves that an `op_id`
  committed; the request it committed is read from that revision (the weld must be present there
  and absent from the revision before), never from the head, so a later weld with matching
  arguments under a reused `op_id` is `OP_ID_REUSE`, not a replay.
- **Only supported content is interpreted.** `welds` and `create-weld` read kinds only from owned,
  `0.1.0`, `parametric` elements, as the structural validator does; a newer-schema or foreign
  `connection` stays inert and is never decoded as a weld.
- **Stored bytes are verified, not interpreted.** `welds` and `create-weld` run the structural
  validator first, so a damaged `connects` record committed through `commit-revision` is refused
  rather than reported or replayed.
- `copy-element` used to answer `NOT_FOUND` for any source that is not a plate or member; for a
  weld it now answers `DEPENDENCY_CONFLICT` as the vocabulary requires.

## Requirement coverage

Domain vocabulary 0.1.0 rules implemented for `connects`: `DV-REL-001` (dangling target),
`DV-REL-003` (endpoint kinds, narrowed to parts), `DV-REL-004` (cardinality, narrowed to two),
`DV-REL-006` (self-link), `DV-REL-007` (duplicate target), `DV-REL-009` and `DV-REL-011` (delete
and copy with links).

BC-WELD: covered **partially**. A weld object with its own identity, the two parts it joins and
explicitly authored type, size, workshop/site and side. Not covered: weld geometry and volume,
weld length, intermittent welds, preparation and bevels, other weld types, all-around and
contour symbols, NDT and quality classes, welded-assembly rules, drawing symbols and weld
schedules. The F02 requirement texts are a local analysis artifact and are not quoted here.

Provenance: the rules come from the repository's domain-vocabulary contract (sections 2.3, 4.6 and
5.1 to 5.3) and F04; the property names and tokens are original. No external product material was
used.

## Evidence

- `apps/beamcraft-cli/tests/welds.rs` (5 end-to-end tests through the binary): a weld writes only
  `authored.usda` and only its own footprint groups, reads both parts, lists back with every
  property, leaves the parts' bodies and the view unchanged; replay and `OP_ID_REUSE`; delete of a
  welded part and copy of a weld are `DEPENDENCY_CONFLICT`; deleting the welds then the part
  works. Refusals of same part twice, unknown part, assembly or weld as a part, a weld that is its
  own part, a taken identity, each missing property, bad tokens, out-of-range and non-finite sizes,
  an unsupported type and an unknown option write no revision. A tampered one-target record is
  refused on read. An `op_id` reused for another weld is `OP_ID_REUSE`; a newer-schema connection
  beside a supported weld stays inert.
- `crates/layer-engine/tests/authored.rs` adds two layer tests (authoring, model kind, ordered
  targets, no body, reported opinions, atomic refusals, loaded-content cardinality, kind and token
  checks, delete and copy evidence from the element index).
- Unit tests cover the model command, the engine decision and the A01 descriptor pin.

## Not done

- `update-weld` ([A15](a15-weld-geometry.md)) edits a weld; changing it from workshop to site does
  not change the assembly.
- No weld quantity is exported to a BOM. The amendment's assembly is exported the way any A01 assembly is.
- `bim:discipline` is still not authored (no first-slice element writes it).
- Domain vocabulary 0.1.0 lists `connection` as reserved (`DV-KIND-004`); implementing it needs
  the owner to admit the kind, with the weld attributes, in the next vocabulary version. This PR
  implements it as specified above and records that decision as open.
- The schema descriptor changed: other open PRs that also edit it will conflict and need the
  earlier-descriptor list extended.

## A06.2 evidence

- `crates/steel/src/engine/weld.rs` unit tests: each amendment case (create named, join third,
  both in one assembly, site, off, both conflicts, assembly identity), the composed footprint
  and its reads; the join and weld-only steps also assert the membership reads of the named
  parts and the conflicts against a concurrent membership write of either (the amendment's
  negative case 3).
- `apps/beamcraft-cli/tests/welds.rs` end to end through the binary: the created assembly is
  listed with its name, main part and both parts; one `undo-revision` removes the weld, the
  assembly and both memberships and `redo-revision` brings all back; the second weld attaches
  the third part; a weld inside one assembly writes only the weld; deleting welds keeps the
  assembly; a site weld and `--assemble off` build nothing; both conflict cases write no
  revision, create no assembly and move no part; replaying an operation recorded before the
  amendment under the default `auto` never adds the assembly. The older A06 suites pin
  `--assemble off`.
- Suites whose subject is another behaviour keep the opt-out explicitly: `validation_layer.rs`
  (welds across an assembly boundary on purpose), `rebase.rs` (the plain weld's read
  dependency), `export_ifc.rs` (the scene's membership).
