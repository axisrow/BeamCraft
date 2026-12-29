# The dimension calculator (`calc`)

Contributor-original BeamCraft code and documentation, MPL-2.0.

Date 2026-12-18. Status: **experimental slice 1** of [fork issue axisrow/BeamCraft#858](https://github.com/axisrow/BeamCraft/issues/858)
(fork issue). Branch `feat/dimension-calculator`, from `origin/master` `9fc350bb`. Amended
2026-12-19 by its next slice, the recorded derived size and `check-model` against it: branch
`feat/858-derived-requirement`, from `origin/master` `bb4e5ce1`. Amended the same day by the
slice of the recorded derived point: branch `feat/858-derived-points`, from `origin/master`
`e38e2938`. Amended 2026-12-25 by the audit of the recorded calculations: branch
`ao/beamcraft-528/check-calculations`, from `origin/master` `cedf5b77`. Amended 2026-12-26 by
the records the audit reads and the rest of the `model` skill: branch
`ao/underscore-input-names/records-and-skill`, from `origin/master` `11fc3f5d`.

## Problem

"I cannot read it" is not a result. A dimension that a source does not show legibly has to be
calculated from the dimensions that are legible, and the product, not the agent, has to do that
calculation: the replica attempt of 2026-12-17 carried four mistakes in hand-made geometry. The
issue is delivered in slices because the whole of it exceeds the repository's diff limit. Slice 1
is the calculator; slice 2a adds the derived requirement as a `record-create` kind and
`check-model` against it (contract section 15.5) for one size; slice 2b extends both to a point,
with the two measures a point needs; slice 3 adds `check-calculations`, the audit of every
recorded derivation (contract section 15.6), and the `model` skill tells the agent to compute,
to record what it derives and to finish with both checks.

## What is implemented

```text
beamcraft calc [--rule ID] [--input NAME=VALUE ...] [--store ROOT] [--profile NAME]
beamcraft record-create --store ROOT --name TEXT --kind derived_requirement --target UUID
    [--axis x|y|z | --measure axis-start|axis-end|top|underside]
    --rule ID --input NAME=VALUE [--input NAME=VALUE ...] --result NAME
    --required-mm MM|X,Y,Z --tolerance-mm MM --read-from TEXT
beamcraft check-calculations --store ROOT [--revision UUID] [--element UUID] [--offset N] [--limit N]
```

| Area | What exists |
|---|---|
| `steel::engine::calc` | The rule registry. A rule has an id, a title, a basis (a geometric statement, or the document, edition, clause and retrieval of a standard), its declared inputs and its computation. `calculate` admits the inputs (declared names, finite values inside the coordinate range, bounded tokens), runs the rule and refuses anything else with a code, a message and the missing inputs named. `verified` re-derives a recorded size or point from its rule, inputs and result name, and refuses a value that is not the rule's own or has the other form. |
| `apps/beamcraft-cli` `calc_cmd` | The read-only command. With no `--rule` it lists the pinned rules. A reply carries `rule`, `basis`, `inputs` and `results`, each result with `value`, `unit` and `formula`. `--profile` resolves a catalogue designation through the project's library chain and enters `h` and `b` with the library and the standard as their source. |
| `beamcraft_model::record` | `DerivedRequirement`, the fourth payload of a record: the target, the measure (`DerivedMeasure`: the extent along a world axis with its size, or a `PointOf` the body must give with its coordinates), the rule, the inputs, the result name, the tolerance and what the inputs were read from. An input name is a word of letters, digits and underscores, so the inputs of every rule record, `plate-outline`'s among them. The creation of a derived requirement refuses a tolerance at or below `DERIVED_TOLERANCE_FLOOR_MM` and names the floor; the reader admits a stored record that carries one. |
| `beamcraft_commands::record` | `derivation` is the calculator's verdict on a recorded derivation; `create_record` refuses a derivation the calculator refuses, so the engine API keeps the guarantee without the CLI. |
| `steel::engine::check` `derived_findings` | The `DERIVED_MISMATCH` rule. A size judges the extent of the target's final evaluated body along the recorded axis against the recorded size. A point is read by `axis_end` or `line_exit` and judged by its distance from the recorded point. Both go through the recorded tolerance and the near-threshold rule. |
| `steel::engine::calc` `audited` | [`verified`] as a verdict instead of a refusal: the stored value is the rule's own (`Current`), the rule derives another value (`Stale`), or the rule does not answer the record (`Unanswered`, with the calculator's refusal). |
| `steel::engine::check` `stored_value_findings` | The audit of the stored values. Each recorded rule runs again over its recorded inputs; a value that is not the rule's own is one `DERIVED_VALUE_STALE` finding with both values, and a rule that does not answer is the same token as `unknown` with what is missing named. |
| `beamcraft_commands::check` `check_calculations` | `check-calculations`: the audit of the stored values and the `DERIVED_MISMATCH` rule over the same records, in the shape of a `check-model` report whose coverage has one row and one bucket per record. |
| Registry | `Route::Calc`, family `calc`, and the `derived_requirement` kind of `record-create` (help, `COMMANDS.md`). `check-calculations` rides `Route::Check` with the options of `check-model`. |
| `skills/beamcraft-model` | The `model` skill: compute with `calc`, record the derivation, finish with `check-model` and `check-calculations`, and treat an unreadable dimension as the start of a calculation. `reference/calc.md` carries captured replies of one run. |
| Q03 contract | Section 15: the rules, the pinned clauses of SP 16.13330.2017 with their retrieval, and a correction to source S2. Section 15.5: the recorded derived requirement, its size and its point. Section 15.6: the audit. |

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
- **One measure for a size: the extent of the final evaluated body along a world axis.** It is
  what the check harness already holds for every checked part (the body's world box, with its
  mesh approximation bound), it satisfies the contract's rule that checks run on final evaluated
  bodies, and it is decided by the existing near-threshold rule with no new geometry.
- **The recorded size is the requirement.** `check-model` compares the model with it and never
  recomputes it. Recomputing every derivation is the audit `check-calculations`, a command of
  its own (below), so that the check of every write reply keeps the cost of the geometry alone.
- **Provenance is required.** `--read-from` states what the inputs were read from. A derivation
  whose inputs came from nowhere would close none of the issue's gap.
- **The calculator's words at the command, a fixed message at the engine API.** A refusal of the
  engine API carries a fixed message (the refusal contract), so `create_record` refuses a bad
  derivation with one of four fixed sentences and keeps the calculator's code; the command
  adapter reports the calculator's own message and missing inputs the way `calc` does.

Decisions of the recorded derived point:

- **Two measures, named by the record.** `axis-start` and `axis-end` read where the member's
  axis meets the end face of its final evaluated body, at its first or second axis point;
  `top` and `underside` read the surface of the body on the vertical line through the recorded
  point. They are the two the slice plan named, and they carry the three point mistakes of the
  issue: the ends of the two chords, the end of the post under the chord, and the top of the
  chord the purlin must rest on. A point record carries no axis: the point itself is the
  requirement.
- **The axis end is read on the body, as one plane.** It is the plane that faces the end of the
  axis, has the whole body on one side, and is crossed by the axis inside the body's length.
  A crossing of the axis with the material would not do: the axis of a hollow section runs
  through its void, and that of an angle or a channel beside its material. Reading the body
  also makes a member trimmed by a plane cut end where the cut is, not where the authored axis
  point is. No such plane is an end the axis never reaches, and several are an end that is not
  one plane — faces meeting off the axis, as a cutting tool leaves them; that is `unknown`,
  never a choice. Two plane cuts that both cross the axis line leave no ambiguity: the plane
  met first is the one whose crossing lies inside the body's length.
- **A surface crossing is proved, not trusted.** The crossing of the line with the body is
  looked for on the mesh's triangles, and the kernel's exact point classification decides it, as
  it decides contact: the point just beyond must be strictly outside the body and the point
  just before on or inside it. The triangles alone fail in two ways that models meet. A
  vertical line through the centre of a face of a symmetric section runs along the diagonal two
  triangles share. A line a rounding outside an edge is placed on the top face by the triangles
  and outside the body by the classification.
- **A point is judged by its distance.** The measured point must lie within the recorded
  tolerance of the recorded one: one measurement, the distance, through the same near-threshold
  rule and with the same uncertainty as a size. A slide along a surface therefore counts like
  an error into it; judging each world axis apart is not delivered.
- **A size keeps its bytes and its attributes.** The content fingerprint of a size is what it
  was, so a recorded creation replays under the same operation id, and a size stores no measure
  attribute: a record of the previous slice reads as it did. A point stores
  `bim:record:measure` and `bim:record:requiredPointMm`, and no axis.

Decisions of the audit:

- **The audit reports and replaces nothing.** A stored value that is no longer what its rule
  derives is a finding, never a correction: the record is model data, and whether the value or
  the rule moved is the owner's to decide. `check-model` keeps its meaning — it compares the
  model with the recorded value — and the audit is the command that asks whether the recorded
  value is still the rule's own.
- **One command, two verdicts.** The audit recomputes each value and judges it on the body. An
  agent needs both to know what to do: a current value and a body that misses it is a modelling
  error; a stale value and a body that meets it is a record to make again.
- **No clash rule inside the audit.** `PART_CLASH` is the expensive part of `check-model` (23.8 of
  26 s at 1,000 elements, as measured in the thread of issue 851) and says nothing about a
  calculation. The two commands run side by side: a store that clashes and whose records are
  current is green under the audit and red under `check-model`, by design. Only the audited
  records' targets get a world body.
- **`DERIVED_VALUE_STALE` for both verdicts on the value.** A value the rule no longer derives is
  `fail`; a rule that does not answer the record — no longer pinned, or refusing the recorded
  inputs now, a number a standard leaves to the design calculation among them — is `unknown` with
  the token `rule_unpinned` or `rule_refused` and the calculator's words and missing inputs in
  the message. A record that cannot be judged is never green and never a wrong red.
- **The coverage counts records.** `check-model` places every element in a bucket; the audit
  places every recorded derivation in one of `recomputed`, `stale` and `unjudged`, with its
  target in the row. The three totals say how much of the model's arithmetic the audit proved.
- **The same scope as the derived rule.** A record is audited when its target is in the scope or
  absent from the model; a target the model carries and a subtree check omits is outside it. One
  predicate decides for both findings, so a record is never in one and out of the other.
- **A `DERIVED_VALUE_STALE` finding names the target and then the record.** The first element
  is the part, as under every finding of the derived rule; the second is the record, with its
  label, so a reply can be followed without `record-list`. A `DERIVED_MISMATCH` finding stays
  the derived rule's own finding, as under `check-model`: the target alone, with the record in
  its basis, so one rule token keeps one shape in both commands.
- **A red audit is a completed check, not a refusal.** The session and `run-script` tell a red
  check from a refused command by the check outcomes, `model_checked` and
  `calculations_checked`, never by the exit code alone: a red audit inside an open batch
  abandons nothing.

Decisions of the records the audit reads:

- **An input name may carry an underscore.** The shape of a recorded input admitted letters and
  digits, and one pinned rule names two of its inputs with an underscore: `plate-outline`,
  `edge_along` and `edge_across`. Its results could be computed and could not be recorded. The
  shape now admits the underscore and nothing else; whether the rule takes the name stays the
  calculator's, as before. The shape sits in the one validator the creator and the reader share
  (`Record::validate`), so what a creation admits, a read admits, and no stored record changes
  its meaning.
- **A tolerance that cannot pass a correct model is refused at the creation, and only there.**
  Half the contact tolerance is the least uncertainty of any measurement the check judges, so a
  body that meets a value exactly is `indeterminate` under a tolerance at or below 0.25 mm: a
  model that is right is never green under it. `record-create` refuses it and names the floor,
  by the analogy of the calculator refusing a clearance outside its set — a record that cannot
  pass is not a requirement. The floor is in `CreateRecord::validate_arguments` and not in
  `Record::validate`, which is also the reader's validator: a floor there would make every
  stored record with such a tolerance unreadable, and with it the store. A record that is
  already stored, or arrives through the raw door, keeps reading and is judged as any record
  is. It is green in one corner only: a recorded size no larger than its own tolerance, hence
  under a quarter of a millimetre, whose lower edge falls at or below zero. The floor is judged
  before a replay is looked for, as the derivation is: a retry under the operation id of a
  creation that an earlier binary stored with such a tolerance is refused instead of replayed,
  and writes nothing either way. The number lives with the record, because the model crate
  cannot see the check's constant, and an assertion that fails the build keeps it half the
  contact tolerance. The floor is a derived requirement's alone; the other kinds of record are
  not touched.
- **The skill shows what it asks for.** The `model` skill names the four steps — compute with
  `calc`, record the value it derived, finish with `check-model` and `check-calculations`, treat
  an unreadable dimension as the start of a calculation — and its reference carries the replies
  of one run of each, as every reference of the skill does.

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

The three point mistakes as recorded points, from the real binary. The roof is the two chords,
the purlin resting on the right chord between x = 12000 and x = 1000, and a 60×200 post under
the chord at x = 6000. Each record takes the value of its `calc` reply and a tolerance of 1 mm.

| Recorded point | Record | Derived | Hand-made | `check-model` |
|---|---|---|---|---|
| Where the purlin rests on the chord | `member-station` `top` of the chord at x = 6000, `--measure underside` on the purlin | z 16602.647 | 14.475 lower: the purlin's axis at 273 cos a over the chord's axis | `DERIVED_MISMATCH`, 14.475 mm, both points |
| The end of the post | `member-intersection` `point` at `side=underside`, `--measure axis-end` on the post | z 16247.353 | z 16602.647: the chord's top line | `DERIVED_MISMATCH`, 355.294 mm |
| The ridge end of each chord | `end-cut` `axis_end` with the lower corner anchored, `--measure axis-end` on each chord | x ±39.311, z 17815.827 | x 0, z 17825: the common axis point | two `DERIVED_MISMATCH`, 40.367 mm each |

On the derived numbers the same four records leave `check-model` green, and `check-calculations`
green with the four records `recomputed`. On the hand-made roof the audit is red with the same
four `DERIVED_MISMATCH` findings, every record still `recomputed`: the arithmetic is right and
the geometry is wrong, and none of the clashes `check-model` reports there is the audit's. The
post of the green model is trimmed flush with the chord's underside by a plane cut through the
derived point, which also shows the axis end read at a cut: the cut is where the record says the
axis ends.

## Not in this slice

- Every measure but the extent along a world axis, the end of a member's axis and a top or
  underside surface on a vertical line: the corners of an end face, the axis of a member at a
  station, a weld leg, a bolt distance. A point is judged by its distance, not axis by axis.
- The dimensions without a basis: the audit covers the recorded derivations, and a dimension
  with no record is not listed.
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
  value admitted, the hand-made 180 refused with both values named); the recorded point (the
  point of `member-station`, `member-intersection` and `end-cut` admitted; a point moved along X
  refused with both points named; a point recorded as a size, a size as a point and a direction
  refused) and every refusal of a derivation (an unpinned rule, a missing input, a design
  calculation, an angle, a result the rule does not give, a malformed input, too many inputs).
- `steel::engine::check::tests`: the derived rule on a synthetic plate — a body that meets the
  size on each axis produces no finding wherever it is placed; a body that misses it is one
  finding with the rule, the inputs, the provenance and the record; a size at the band edge
  stays `indeterminate`; an unresolved target is `unknown` and one outside the scope is not
  judged. The point measures on evaluated bodies: the axis end of a hollow section whose axis
  runs through its void, at a square end and at an oblique plane cut, against the authored
  points and the closed form to 1e-9 mm; two plane cuts that both cross the axis line end at
  the first; a body whose end is two faces meeting off the axis `unknown`; the top
  and the underside of a sloped 60×200 member at a station above the axis and at a station above
  the centre of the face — where the line runs along the diagonal two triangles share — and
  through the void of the hollow section; the hand-made offset a finding with both points and
  their distance; a plate for an axis end, a line a rounding outside an edge and a line that
  misses the body `unknown` (`measure_unresolved`).
- `apps/beamcraft-cli` `tests/calc.rs`, through the real binary: the reply, its basis and the
  listing; the refusal codes and the `missing_inputs` diagnostic; the catalogue lookup with its
  source, and its refusal of an angle for the member rules; four catalogue members whose
  `inspect-elements` boxes equal the `section-frame` box; the roof of the issue, green on the
  derived numbers and red on the hand-made ones; and the recorded derived size on the tube —
  the record reads back unchanged and `check-model` is green on the body that meets it, red with
  one `DERIVED_MISMATCH` finding (180 against 140, with the rule, the inputs and the provenance)
  on the rolled body, `unknown` (`target_unresolved`) on a target that is no part, and refused
  at `record-create` for every derivation the calculator refuses. The recorded derived points
  of the roof, with the numbers of the table above: four records read back with their measure
  and no axis or size; `check-model` green on the derived roof and red with four
  `DERIVED_MISMATCH` findings on the hand-made one; `unknown` (`measure_unresolved`) for a point
  whose station lies beside the tube; refused at `record-create` for a hand-made point, a size
  recorded as a point, a direction, and every malformation of the point form.
- `steel::engine::calc::tests`, `audited`: `Current` for the rule's own size and point, `Stale`
  for the hand-made 180 and for a point moved, `Unanswered` for a rule that is not pinned, a
  design calculation and a missing input.
- `steel::engine::check::tests`, `stored_value_findings`: a stored size the rule does not derive
  is one `DERIVED_VALUE_STALE` finding with both values, the rule, the inputs and the record,
  and the rule's own value is no finding; a stored point likewise, with both points and their
  distance; a rule that no longer answers is `unknown` with `rule_unpinned` or `rule_refused`
  and what is missing in the message; a target outside a subtree check is not audited, and one
  absent from the model is.
- `apps/beamcraft-cli` `tests/calc.rs`, `check-calculations` through the real binary: the
  derived roof is green with its four records `recomputed`, one coverage row each; the hand-made
  roof is red with the same four `DERIVED_MISMATCH` findings `check-model` gives and no stale
  record; a store whose two tubes clash is green under the audit and red under `check-model`;
  the findings page and `--element` narrow the reply while the status, counts and coverage stay
  whole; a record whose target is no part is `unknown` (`target_unresolved`); a store without
  records is green and says so. The stale and the unjudged verdicts reach the binary through a
  record edited in the authored layer and committed by the raw door: 140.5 where the rule
  derives 140 leaves `check-model` green and the audit red with one `DERIVED_VALUE_STALE`
  finding, both values, the record's own label as the second element and the row `stale`; the
  hand-made 180 is stale and missed by the body, two findings for one record; a rule id that is
  no longer pinned is `unknown` (`rule_unpinned`), the row `unjudged`, and the exit 0.
- `apps/beamcraft-cli` `tests/task_checks.rs`: a red audit inside an open batch abandons
  nothing — the write after it is still a drafted one and `batch-commit` lands — and a task
  script that carries it is not a refused script.
- `beamcraft_model::record::tests`: an input name with an underscore is admitted, and a name
  with a hyphen, a space, a dot or no name is not; the creation refuses a tolerance at the
  floor, below it and zero and names the floor, while the reader's validator admits the same
  records; a tolerance above the floor records, and a corner-cut requirement keeps a tolerance
  of zero.
- `apps/beamcraft-cli` `tests/calc.rs`, `plate-outline` through the real binary: the rule gives
  600 by 400 for the bolt rows; the size records with its underscored inputs, reads back with
  each as it was given, leaves `check-model` green on a 600 plate and is `recomputed` by the
  audit. On a plate cut 650 the record is red with one `DERIVED_MISMATCH` finding, 650 against
  600, carrying the rule, the inputs, the provenance and both values, and the audit is red with
  the same finding and no stale record.
- `apps/beamcraft-cli` `tests/calc.rs`, the floor through the real binary: 0.25, 0.2 and 0 are
  refused with the floor in the message and nothing is stored; 0.3 records and the body meets
  it; the same record edited to 0.25 in the authored layer and committed by the raw door still
  lists, and `check-model` answers `unknown` — the body meets the value exactly and stays
  undecidable, which is why the creation refuses the tolerance.
- Both ways, for the records: with the two changes absent and the tests kept, the two model
  suites and the two binary suites fail — `edge_along` is refused as the shape of an input, and
  a tolerance of 0.25 is recorded, its own write summary `unknown`.
- The skill reference, read against its captured run: each JSON block of
  `skills/beamcraft-model/reference/calc.md` is contained, key for key and value for value, in
  a reply of that run, and the binary of the final head prints the same replies (the ids are
  time-based and differ per run).
- Both ways, for the audit: with the two session sites back on the literal `model_checked` and
  the audit's own call removed, those three suites fail — the session answers `batch_abandoned`,
  `element_updated` and `rejected`; the stale store exits 0; the unpinned rule is `green`.
- Both ways: with the derived rule disabled in the command layer the two negative suites fail
  (the rolled body stays green, the unresolved target is not reported) and the positive ones
  pass; with the calculator's verdict disabled the hand-made 180 is recorded and its suite
  fails. For the point: with the point branch of the rule skipped the four point suites of the
  engine fail, each on its negative case; with the proof of a surface crossing skipped, a line a
  rounding outside the edge of the plate reads as a point of the plate and is judged `fail`,
  where the proof keeps it `unknown`.
- No USD field, schema version or binary snapshot of an existing element changes: `calc` reads
  libraries and writes nothing, and a derived requirement is a record payload whose point form
  carries two attributes no record carried before (`bim:record:measure`,
  `bim:record:requiredPointMm`); a size carries what it carried. `check-calculations` reads
  the store and writes nothing.