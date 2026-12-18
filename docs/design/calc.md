# The dimension calculator (`calc`)

Contributor-original BeamCraft code and documentation, MPL-2.0.

Date 2026-12-18. Status: **experimental slice 1** of [#858](https://github.com/axisrow/BeamCraft/issues/858)
(fork issue). Branch `feat/dimension-calculator`, from `origin/master` `9fc350bb`.

## Problem

"I cannot read it" is not a result. A dimension that a source does not show legibly has to be
calculated from the dimensions that are legible, and the product, not the agent, has to do that
calculation: the replica attempt of 2026-12-17 carried four mistakes in hand-made geometry. The
issue splits in two PRs because the whole of it exceeds the repository's diff limit. This slice
is the calculator; the derived requirement as a `record-create` kind, `check-model` against it,
the `check-calculations` audit and the rest of the `model` skill are slice 2.

## What is implemented

```text
beamcraft calc [--rule ID] [--input NAME=VALUE ...] [--store ROOT] [--profile NAME]
```

| Area | What exists |
|---|---|
| `steel::engine::calc` | The rule registry. A rule has an id, a title, a basis (a geometric statement, or the document, edition, clause and retrieval of a standard), its declared inputs and its computation. `calculate` admits the inputs (declared names, finite values inside the coordinate range, bounded tokens), runs the rule and refuses anything else with a code, a message and the missing inputs named. |
| `apps/beamcraft-cli` `calc_cmd` | The read-only command. With no `--rule` it lists the pinned rules. A reply carries `rule`, `basis`, `inputs` and `results`, each result with `value`, `unit` and `formula`. `--profile` resolves a catalogue designation through the project's library chain and enters `h` and `b` with the library and the standard as their source. |
| Registry | `Route::Calc`, family `calc` (help, `COMMANDS.md`). |
| Q03 contract | Section 15: the rules, the pinned clauses of SP 16.13330.2017 with their retrieval, and a correction to source S2. |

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
| Vertical 180×140×6 tube (GOST 30245-2003) | `section-frame` | x 140, y 180 | 180 along X | `inspect-elements` gives the box −70..70 by −90..90 |
| Two chords at the ridge | `end-cut` `cut=square` `corner=underside` | axis end 39.311 from the ridge in plan and 40.367 back along the axis | both axis ends at (0, 0, 17825) | Green with the derived ends; the common axis point is red with two `PART_CLASH` findings |

A square cut through the common axis point reaches (h/2) sin a = 39.311 mm past the ridge plane
below the axis point, into the other chord. With the corner anchored, the lower corner of each
end face lies in the vertical plane through that axis point and the face stays on its own side.

## Not in this slice

- The derived requirement record, `check-model` against derived values and
  `check-calculations` (slice 2 of the issue).
- Every clause of the other standards; the stiffener rules of SP 16.13330.2017 (the thickness
  formula is an image in the retrieved mirror); the items of Table 40 and 14.1.7 that section
  15.2 of the Q03 contract lists as not computed.
- A point at a distance along a line: `resolve-construction-point` already computes it.
- Structural design and the choice of a section by its loads.

## Verification

- `steel::engine::calc::tests`: one test per rule against the independent numbers above and the
  values of the retrieved clauses; the refusals (a rule not pinned, a missing input, an
  undeclared, repeated or unadmitted input, a clearance outside its set, a least leg left to the
  design calculation, lines that do not meet, a vertical axis).
- `apps/beamcraft-cli` `tests/calc.rs`, through the real binary: the reply, its basis and the
  listing; the refusal codes and the `missing_inputs` diagnostic; the catalogue lookup with its
  source, and its refusal of an angle for the member rules; four catalogue members whose
  `inspect-elements` boxes equal the `section-frame` box; and the roof of the issue, green on the
  derived numbers and red on the hand-made ones.
- No USD field, schema version or binary snapshot of an existing element changes: `calc` reads
  libraries and writes nothing.