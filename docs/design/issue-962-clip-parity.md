# Source parity suite for the reference clip (#962)

[`video1`](../../apps/beamcraft-cli/tests/video1.rs) replays the owner's reference clip of
[#946](https://github.com/axisrow/BeamCraft/issues/946) against the real `beamcraft` binary. It is
the reproducible half of the acceptance of [#962](https://github.com/axisrow/BeamCraft/issues/962):
the measured verdicts, the gate receipts and the comparison with the other legs stay in that issue.

The clip is a private observation note (`AGENTS.md` §1.1). The suite records its numbers and the
frames they were read at: 60 fps, so frame `n` is at `n / 60` seconds. A test asserts what the clip
shows. Where BeamCraft answers something else today, the comment at the assertion gives both values,
and nothing calls that a match.

## Model: "Model in clicks"

| Frame | The clip shows | The suite asserts |
| --- | --- | --- |
| 750 (12.5 s) | `B1 3 COLUMN HEA400 6000`, `B2 2 RAFTER IPE400 12093.4`, `B3 2 RAFTER IPE400 7648.5`, all S355J2; 2250.0, 1603.6 and 1014.2 kg | the same seven members from the EN 10365 and EN 10025 libraries, by kind, name, profile, length and material; the rafter masses to 0.1 kg |
| 795 and 825 (13.25 and 13.75 s) | Move / copy of 7 objects, dX 0, dY 6000, dZ 0, 5 copies | `array-linear --distances 5*6000`: each of the seven once in every frame, 42 distinct ids |
| 930 (15.5 s) | `B1 18`, `B2 12`, `B3 12`; 13500.0, 9621.5 and 6085.2 kg, 29206.7 in total | 18, 12 and 12; masses as above |

The clip gives lengths, not end points. The frame is the fixture's own: two naves whose rafters run
from column top to ridge at the only slope the clip shows (frame 1980: 1261.25 over 12000).

What is not matched there:

- **Column mass.** The clip weighs a column at its catalogue's nominal 125.0 kg/m, 750.0 kg.
  BeamCraft derives 124.815 kg/m from the section area, 748.89 kg. The suite allows the 1.11 kg per
  column and nothing more: the whole model weighs 29186.9 kg against 29206.7 kg.
- **Part list and marks.** The clip lists three marks, B1, B2 and B3 with 18, 12 and 12, each with
  its length, a surface area (206.91 m² for eighteen columns) and a weight. BeamCraft answers from
  two exports, and the suite records both answers as they are, not as a match. `export-bom` groups
  by kind, profile and material: two rows, one of 24 IPE400 rafters of both lengths, with a sum of
  section areas (0.29 m² for the columns) in place of a surface. `preview-numbering` gives the
  columns `C1` and the rafters `B1` to `B4`, six each: a rising and a falling rafter of one length
  get a mark of their own. The preview writes nothing.

## End plates

| Frames | The clip shows | The suite asserts |
| --- | --- | --- |
| 1980, 2700 to 2862, 2820 | Beam 5: IPE450 rising 1261.25 over 12000 from Z 8000. End plate 25: PL20*210, 502.5 long, 25 beyond the flanges, M20 in a Ø22 hole, 55 from each end, gauge 110, 4 rows, 8 holes, 16.1 kg; its sheet `50 · 110 · 50` and `55 · 130.8 · 130.8 · 130.8 · 55` | the plate hung from the `member-station` rule at the plumb cut of the rafter: 452.48 deep, and 50 more is the 502.5 of the clip. Holes at `u` 50 and 160 and `v` 55, 185.833, 316.667 and 447.5, radius 11, through the plate and the HEA400 column and never the rafter; 16.09 kg |
| 1320 | End plate 65, first state: PL15*180, 437.9 long, 15 beyond the flanges, M20 in a Ø22 hole, 50 from each end, 3 rows, 6 holes, 9.0 kg | the same on an IPE400 at 11.3 degrees, the slope that makes 437.9 from 407.90 |
| 1440 to 1620 | bolt 27, hole 29 and 5 rows edited into the same connection | refused: through its owner a plate takes the station spacing and one gauge only (`INVALID_ARGUMENT`), and the head does not move |
| 1500, 1620 | End plate 65, last state: M27 in a Ø29 hole, 5 rows, 10 holes, 8.5 kg | a joint of its own. `--hole-clearance 2` gives the Ø29 of the clip where the clearance of the European library gives Ø30 |
| 3300 to 3405 | extension up/down 25 to 90 and extension sides 10 to 28: PL20*246, 632.5 long, 23.7 kg | refused: `move-plate-edge` on the driven plate is `DEPENDENCY_CONFLICT` and the head does not move (#965) |

Each joint is one atomic script, as [the ownership note](issue-960-end-plate-ownership.md)
prescribes. The suite also reads one `end_plate_v1` record over the five parts, one workshop
assembly with the rafter as its main part, one contact weld, and that no rule of `check-model`
fails. The answer of that check is pinned per joint as an answer and not as a pass, as
[the matrix of #961](issue-961-end-plate-acceptance-matrix.md) pins it: `green` with the six holes
per host of the first state of end plate 65, `unknown` with eight and with ten, where the contact
of the column and the plate stays undecided. That says nothing about design adequacy.

Three things there are the fixture's or remain unmatched:

- The rafter runs along +Y. Beam 5 of the clip runs along +X, but an unrolled HEA400 column
  presents its flange to +Y and a rolled member cannot be drilled (`UNSUPPORTED_GEOMETRY`).
- The length of beam 5 is not matched. The clip lists 11877.1 mm; 12066.10 mm lie between the two
  points its own panel gives. The approximately 189 mm difference might reflect an unseen
  joint allowance, but its cause is not established by the clip or this suite.
- The stations of end plate 65 follow the rule of the drawn plate: the clip draws no sheet of
  that one.

## Not in this suite

- The gauge and row edits of end plate 25, 110/4 then 170/4 then 170/6:
  [the acceptance matrix of #961](issue-961-end-plate-acceptance-matrix.md).
- The sheet that follows an edit, by `refresh-drawing`, `publish-drawing` and `export-drawing`:
  #969, tested by `bolt_groups::end_plate::drawing`.
- A single-part sheet of the plate, dimensions on the holes and the gauge, an isometric view and
  DXF: not offered.
- Placement under every column of the reference model is not tested here. [#967](issue-967-base-plate-ownership.md)
  now provides a scoped `base_plate_v1` and `ANCHOR-M30` contract using a synthetic fixture
  (#980), not native or whole-model parity. Bolts through the rafters, the round tie, and one
  command for all beams or all columns remain outside this suite.
- The native application.

## Where it is tested

From the repository root:

```sh
cargo build --locked -p beamcraft-usd-worker --bins
cargo test --locked -p beamcraft-cli --test cli -- video1::
```
