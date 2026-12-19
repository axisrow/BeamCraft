# The dimension calculator (`calc`)

Contributor-original BeamCraft code and documentation, MPL-2.0.

Date 2026-12-18. Status: **experimental slice 1** of [#858](https://github.com/axisrow/BeamCraft/issues/858)
(fork issue). Branch `feat/dimension-calculator`, from `origin/master` `9fc350bb`. Amended
2026-12-19 by its next slice, the recorded derived size and `check-model` against it: branch
`feat/858-derived-requirement`, from `origin/master` `bb4e5ce1`.

## Problem

"I cannot read it" is not a result. A dimension that a source does not show legibly has to be
calculated from the dimensions that are legible, and the product, not the agent, has to do that
calculation: the replica attempt of 2026-12-17 carried four mistakes in hand-made geometry. The
issue is delivered in slices because the whole of it exceeds the repository's diff limit. Slice 1
is the calculator; slice 2a adds the derived requirement as a `record-create` kind and
`check-model` against it (contract section 15.5); the `check-calculations` audit and the rest of
the `model` skill remain open.

## What is implemented

```text
beamcraft calc [--rule ID] [--input NAME=VALUE ...] [--store ROOT] [--profile NAME]
beamcraft record-create --store ROOT --name TEXT --kind derived_requirement --target UUID
    --axis x|y|z --rule ID --input NAME=VALUE [--input NAME=VALUE ...] --result NAME
    --required-mm MM --tolerance-mm MM --read-from TEXT
```

| Area | What exists |
|---|---|
| `steel::engine::calc` | The rule registry. A rule has an id, a title, a basis (a geometric statement, or the document, edition, clause and retrieval of a standard), its declared inputs and its computation. `calculate` admits the inputs (declared names, finite values inside the coordinate range, bounded tokens), runs the rule and refuses anything else with a code, a message and the missing inputs named. `verified` re-derives a recorded size from its rule, inputs and result name and refuses a size that is not the rule's own. |
| `apps/beamcraft-cli` `calc_cmd` | The read-only command. With no `--rule` it lists the pinned rules. A reply carries `rule`, `basis`, `inputs` and `results`, each result with `value`, `unit` and `formula`. `--profile` resolves a catalogue designation through the project's library chain and enters `h` and `b` with the library and the standard as their source. |
| `beamcraft_model::record` | `DerivedRequirement`, the fourth payload of a record: the target, the world axis, the rule, the inputs, the result name, the size, the tolerance and what the inputs were read from. |
| `beamcraft_commands::record` | `derivation` is the calculator's verdict on a recorded derivation; `create_record` refuses a derivation the calculator refuses, so the engine API keeps the guarantee without the CLI. |
| `steel::engine::check` `derived_findings` | The `DERIVED_MISMATCH` rule: the extent of the target's final evaluated body along the recorded axis against the recorded size, through the recorded tolerance and the near-threshold rule. |
| Registry | `Route::Calc`, family `calc`, and the `derived_requirement` kind of `record-create` (help, `COMMANDS.md`). |
| Q03 contract | Section 15: the rules, the pinned clauses of SP 16.13330.2017 with their retrieval, and a correction to source S2. Section 15.5: the recorded derived requirement. |

## Decisions

- **One place, pinned.** Every dimension an agent may need is computed here. A rule id that is
  not pinned is refused (`NOT_FOUND`) with the pinned ids named; it is never inferred. A number
  a standard leaves to the design calculation is refused (`DEPENDENCY_UNAVAILABLE`) with that
  named — a missing input, never "unreadable".
- **The engine's member frame, not a second convention.** The member rules call
  `geom::MemberFrame`, the frame the kernel sweeps the section in. For a vertical member its
  width axis is world X and its height axis world Y; on a sloped axis the height axis is the
  projection of world Z onto the plane normal to the axis.
- **Values are numbers, points or tokens.** Millimetres and radians in, as everywhere in the
  CLI; results also give degrees where an agent reads an angle more easily there.
- **`--profile` reads the library chain only.** A profile defined just in the model's head is
  not read; the refusal says so and asks for `h` and `b`.
- **A section is its centred rectangle.** The member rules assume material at +h/2 and −h/2 on
  the vertical through the axis. For them `--profile` refuses an angle, a Z, an omega section
  and a custom outline, and says why; `section-frame`, which needs only the box, takes every
  shape. A zero-length vector between two points is refused: it has no direction.
- **The standard stays in the id.** Which standard applies is a per-project decision (Q03
  section 3.2). Nothing is selected by default; a rule of another standard is a new row.

Decisions of the recorded derived size:

- **The product re-checks the number the agent computed.** The agent records a size it has
  already got from `calc`, and `record-create` runs the recorded rule over the recorded inputs
  before anything is stored. A size that is not the rule's own value — computed by hand, or
  copied from another calculation — is refused with both values named. The alternative, letting
  `record-create` compute the size and take no number from the agent, would drop that check: the
  number the agent meant to use is exactly what has to be verified.
- **One measure: the extent of the final evaluated body along a world axis.** It is what the
  check harness already holds for every checked part (the body's world box, with its mesh
  approximation bound), it satisfies the contract's rule that checks run on final evaluated
  bodies, and it is decided by the existing near-threshold rule with no new geometry. The point
  results of the rules (a member end, a surface at a station) get their measures in a later
  slice.
- **The recorded size is the requirement.** `check-model` compares the model with it and never
  recomputes it: recomputing every derivation against the authored geometry is the audit the
  issue calls `check-calculations`, which is not delivered.
- **Provenance is required.** `--read-from` states what the inputs were read from. A derivation
  whose inputs came from nowhere would close none of the issue's gap.
- **The calculator's words at the command, a fixed message at the engine API.** A refusal of the
  engine API carries a fixed message (the refusal contract), so `create_record` refuses a bad
  derivation with one of four fixed sentences and keeps the calculator's code; the command
  adapter reports the calculator's own message and missing inputs the way `calc` does.

## The numbers of the issue

The chord is 35Б1 (GOST 26020-83: h 346, b 155) on the 2800/12000 slope of the hall: angle
13.134022°, cos 0.973841, sin 0.227230. The expected values of the tests come from an
independent script on the same formulas, not from the calculator.

| Quantity | Rule and result | Derived | Hand-made | What the engine says |
|---|---|---|---|---|
| Top of the chord above an axis point | `member-station` `offset_mm` = h / (2 cos a) | 177.647 | 173 cos a = 168.474 | A 60×200 purlin placed with the hand-made offsets sinks 14.47 mm into the chord and `check-model` reports `PART_CLASH`; on the derived ones the roof is green |
| Vertical depth of the chord | `member-station` `depth_mm` = h / cos a | 355.294 | 346 cos a = 336.949 | |
| Half-height of a square end face at the axis end | `end-cut` `cut=square` | (h/2) cos a = 168.474 | | The quantity the replica's number belongs to |
| End of a diagonal at x = 6000 | `member-intersection` `side=underside` against `side=top` | z 16247.353 against 16602.647 | | 355.294 apart: the issue's 355 mm is the depth of the chord |
| Vertical 180×140×6 tube (GOST 30245-2003) | `section-frame` | x 140, y 180 | 180 along X | `inspect-elements` gives the box −70..70 by −90..90. The size recorded as a derived requirement (140 along X) leaves `check-model` green on that body; the same tube rolled by a quarter turn is `DERIVED_MISMATCH`, measured 180 against the recorded 140 |
| Two chords at the ridge | `end-cut` `cut=square` `corner=underside` | axis end 39.311 from the ridge in plan and 40.367 back along the axis | both axis ends at (0, 0, 17825) | Green with the derived ends; the common axis point is red with two `PART_CLASH` findings |

A square cut through the common axis point reaches (h/2) sin a = 39.311 mm past the ridge plane
below the axis point, into the other chord. With the corner anchored, the lower corner of each
end face lies in the vertical plane through that axis point and the face stays on its own side.

## Not in this slice

- Every measure but the extent along a world axis: an axis end, a surface at a station, the
  top of a sloped member. The point results of the rules cannot be recorded.
- `check-calculations`, the audit of all the agent's numbers, and the rest of the `model`
  skill.
- Every clause of the other standards; the stiffener rules of SP 16.13330.2017 (the thickness
  formula is an image in the retrieved mirror); the items of Table 40 and 14.1.7 that section
  15.2 of the Q03 contract lists as not computed.
- A point at a distance along a line: `resolve-construction-point` already computes it.
- Structural design and the choice of a section by its loads.

## Verification

- `steel::engine::calc::tests`: one test per rule against the independent numbers above and the
  values of the retrieved clauses; the refusals (a rule not pinned, a missing input, an
  undeclared, repeated or unadmitted input, a clearance outside its set, a least leg left to the
  design calculation, lines that do not meet, a vertical axis); the recorded size (the rule's
  value admitted, the hand-made 180 refused with both values named) and every refusal of a
  derivation (an unpinned rule, a missing input, a design calculation, an angle, a point, a
  result the rule does not give, a malformed input, too many inputs).
- `steel::engine::check::tests`: the derived rule on a synthetic plate — a body that meets the
  size on each axis produces no finding wherever it is placed; a body that misses it is one
  finding with the rule, the inputs, the provenance and the record; a size at the band edge
  stays `indeterminate`; an unresolved target is `unknown` and one outside the scope is not
  judged.
- `apps/beamcraft-cli` `tests/calc.rs`, through the real binary: the reply, its basis and the
  listing; the refusal codes and the `missing_inputs` diagnostic; the catalogue lookup with its
  source, and its refusal of an angle for the member rules; four catalogue members whose
  `inspect-elements` boxes equal the `section-frame` box; the roof of the issue, green on the
  derived numbers and red on the hand-made ones; and the recorded derived size on the tube —
  the record reads back unchanged and `check-model` is green on the body that meets it, red with
  one `DERIVED_MISMATCH` finding (180 against 140, with the rule, the inputs and the provenance)
  on the rolled body, `unknown` (`target_unresolved`) on a target that is no part, and refused
  at `record-create` for every derivation the calculator refuses.
- Both ways: with the derived rule disabled in the command layer the two negative suites fail
  (the rolled body stays green, the unresolved target is not reported) and the positive ones
  pass; with the calculator's verdict disabled the hand-made 180 is recorded and its suite
  fails.
- No USD field, schema version or binary snapshot of an existing element changes: `calc` reads
  libraries and writes nothing, and a derived requirement is a new record payload whose
  attributes no existing record carries.