# Sweep of the 5,000-object store and the section route

Issue 850 (fork `axisrow/BeamCraft`), the proposal of 2026-12-25 (comment `issuecomment-8039861298`).
Worker `<session>`, 2026-12-26. Measurement only: no repository file changed, no PR.

## Summary

1. **A drafted line costs by the bytes of its store, not by what it changes.** 0.7 to 1.0 s per MB of
   layers up to 17 MB. In a store of array-copied parts that is 2.1 to 3.1 ms per object; at 5,052
   to 5,100 objects (16.6 to 17.3 MB) one line takes 14 to 19 s. The 2,500 bolt-group and weld lines
   of the proposed store A would take about 15 hours (arithmetic, 13 to 21 by the coefficients of the
   two stores measured).
2. **One prepare that creates many elements costs what one line costs.** An array of 200 parts is
   11 to 14 s at 4,200 to 5,000 objects; `import-ifc` lands 273 beams in 17.6 to 22.3 s into the
   5,100-object store. The 5,004 parts of store A were built in 7.7 minutes.
3. **Sections cannot carry a hall.** `connect-project` pins at most 16 source layers and a
   coordination store holds 4 connections: four sections of 12 parts are drawn, the fifth is refused.
4. **The reads of one store stop early.** `open-revision` answers at 3,384 objects and refuses at
   3,802; `check-model` answers at 2,526 and refuses at 5,076; `inspect-elements` as a whole refuses
   from 834.
5. **A bolt is heavy in bytes.** A two-bolt group adds 19 to 46 KB of layers; by these bytes the
   proposed 5,000-object store holds 34 to 67 MB and the ceilings of a revision (64 MiB, 32 MiB per
   layer) are reached between 5,000 and 10,000 objects of that mix.

## Method

- Master `120d0ffa`, one `dist` build of `beamcraft`, `beamcraft-ui` and `beamcraft-usd-worker`
  (`cargo build --locked --profile dist`, about 18 minutes).
- Machine: the owner's desktop in use (Apple M5, 4 P and 6 E cores). `load1` was 7 to 23 during the
  runs and is written into every record; the timed process itself held 93 % of one core. Timings under
  `load1` above 14 are marked where they matter. Medians of at least 3; every drafted line is one
  sample.
- Every fixture was authored by the real CLI: a `beamcraft session` with `batch-open` / `batch-commit`,
  identities from `id-new --count 1000` (the cap of one call), explicit `--op-id` and `--revision-id`
  on arrays and commits, `BEAMCRAFT_CHECKS_SUMMARY=off` during the builds. One process at a time.
- Per line: wall from the line written to its reply read, the reply's bytes, the store's objects and
  the bytes of its layers before the batch (read off the head manifest on disk), the journal's growth
  per commit. The CLI was busy for about 1 h 32 min in all.
- Determinism: two stores built by the same lines hold the same element identities, the same digests
  for every per-element layer and the same structure digest; only `authored.usda` differs (it carries
  the project's own ids).

## Fixtures

| Store | Content | How |
|---|---|---|
| A | 12 rows of 208 or 209 cells: 5,004 parts (35 arrays, 51 lines), plus 4 levels of samples (6 beams, 6 plates, 6 two-bolt groups, 6 welds each): 5,100 objects, 5,056 layers, 17.3 MB | rows by `array-linear` of at most 100 cells, one commit per row; samples drafted line by line at 834, 2,526, 5,052 and 5,076 objects |
| `cal` | the proposed mix at a fifth of the proposal's bay: 180 of each kind, 720 objects, 5.6 MB | every object drafted line by line, 9 commits, 16.8 min |
| A-at-834, A-at-2526 | copies of A at two sizes | snapshots after rows 1 and 5 |
| S0 to S5 | six section stores, two rows each (834 parts), the same cells at the same places and identities as A | parts only |
| X0 to X5, X | six sections of 6 cells (12 parts, 16 layers) and one store holding the same 72 parts | the section route at the largest size a connection pins |
| B | the coordination store: X0 to X3 connected with a declared placement (identity) | `connect-project` four times |
| Pg | six rows with a 20 mm gap between each plate and its beam: 2,502 parts | the separated topology |
| L1, L2, M1 | 835 plates, 2,501 plates, 835 beams, nothing else | single-kind stores for the cost of a line against bytes and count |
| `bank-0` to `bank-4` | 273 beams each, exported to IFC | the source of `import-ifc` |

The cell: a 5 m IPE200 beam (axis at z = 1000), a cap plate 250 x 150 x 12 resting on the top
flange at the far end, two M20 bolts with generated holes through plate and flange 30 mm beside the
web, one 6 mm fillet weld (`--assemble off`), S235J0, environment `europe`. Cells 6 m apart along X,
rows 8 m apart.

**What differs from the proposal, and why.** Store A was to hold 1,250 of each kind drafted line by
line; measure 1 shows that this is about 15 hours, so store A is the parts by arrays plus samples of
each kind at four sizes, and the full mix was built once at 720 objects. Store B was to join six
sections of about 830 elements; all six were refused (wall 5), so B joins four sections of 12 parts.
`import-elements` has no command on master, so its cost is not measured; arrays and `import-ifc` stand
for "one prepare, many elements".

## The eight measures

| # | Measure | Result (medians) | Against the target row |
|---|---|---|---|
| 1 | A drafted line per kind at 0, 834, 2,526 and 5,052 to 5,100 objects | 0.7 to 1.0 s per MB of layers. At 5,052 to 5,100 objects: beam 14.6 and 15.9 s, plate 15.7 and 13.8 s, two-bolt group 19.1 and 17.3 s, weld 17.0 and 19.2 s (two levels of 6 lines) | 2,500 such lines at the size of the proposed store: about 15 h. Ten minutes hold 31 to 41 lines at this size |
| 2 | `batch-commit` against the 120 s ceiling | 2.1 to 5.9 s for 2 to 5 commands adding 416 to 418 objects, at 418 to 5,050 objects; 0.4 to 5.5 s for 6 to 12 lines; 0.6 to 3.5 s for 17 to 60 lines in `cal`. Slowest single line 25.5 s | holds: every commit measured is 20 to 57 times under the ceiling |
| 3 | Bytes per object per kind | beam by array 3.4 KB, plate by array 2.75 KB, beam by its own line 9.2 KB, weld 1.2 KB, two-bolt group 19 to 46 KB; A holds 17.3 MB at 5,100 objects | arithmetic on these bytes: the proposed 5,000-object store holds 34 to 67 MB, a hall of 10,000 such objects 67 to 135 MB. The 64 MiB of a revision and the 32 MiB of a layer are reached between 5,000 and 10,000 objects of the proposed mix; 26,341 does not fit |
| 4 | Journal per batch | 28 KB per 416-object commit (65 B per new layer, about 720 B per commit), 1.6 KB per 12-line batch, 0.7 KB per weld batch; 0.36 MB after 30 revisions at 5,100 objects | not a limit now. By the intents before PR 892 (`910 + 65n`, from the thread of issue 865) one write at 5,052 objects wrote 329 KB: 51 per cap |
| 5 | Reads at 834, 2,526 and 5,100 objects | table below | `open-revision` stops between 3,384 and 3,802 objects; a page of 20 elements takes 9.2 to 9.5 s at 5,100; the whole store by pages of 50 takes 742 s |
| 6 | `check-model`, summary off and on | 2.0 to 2.6 s at 834 parts resting; 7.1 to 7.8 s at 2,526 resting (1,263 pairs) against 3.7 to 4.8 s separated; 10.7 to 11.2 s at 720 mixed; refused at 5,076. One write in its own process at 5,100: 14 to 16 s summary off, 22 to 24 s on | the acceptance run of the epic ends with `check-model` on the result: it has no answer above 2,526 to 5,076 objects |
| 7 | `export-view`, `screenshot-view`, the window's first refresh | 5,058 elements: 8.5 to 8.7 s, 22 to 25 s, 12.9 to 14.2 s. 834: 1.0 s, 4.1 s, 2.9 s. 72: 0.13 s, 0.5 s, 0.4 to 0.6 s. Coordination store (4 x 12): 0.11 to 0.15 s, 0.4 to 0.6 s, 0.27 to 0.46 s | "the view in five seconds": 1.7 to 2.8 times over at a fifth of the demo's size (2.6 to 2.8 ms per element to the first refresh); 26,341 elements would be 68 to 74 s (arithmetic) |
| 8 | `import-ifc` and `cut-by-part` at full size | `import-ifc`, 273 beams: 3.4 to 4.2 s into an empty store, 17.6 to 22.3 s into the 5,100-object store. Array of 200 parts: 11 to 14 s at 4,200 to 5,000 objects. `cut-by-part` with a beam as the tool: 12.2 to 13.7 s at 5,100. `create-plate` in its own process: 15 to 20 s | the skeleton of 5,004 parts took 7.7 minutes (35 arrays, 51 lines, 12 commits). "26,341 solids in ten minutes": the array path itself grows with the store (a row of 416 parts costs 20 s + 9.9 ms per object in it), so 10,000 parts are about 28 minutes and 26,341 about 2.7 hours (arithmetic), if the ceilings allowed them |

### Measure 1: one drafted line against the size of the store (seconds, medians)

| Store | Objects | MB | `create-member` | `create-plate` | `create-bolt-group` | `create-weld` | `array-linear`, about 200 elements |
|---|---|---|---|---|---|---|---|
| T (6 cells) | 1 to 24 | 0.03 to 0.09 | 0.02 to 0.03 | 0.02 to 0.03 | 0.17 to 0.50 | 0.10 to 0.12 | |
| `cal` | 1 to 240 | 0.7 to 1.8 | 0.04 | 0.04 | 1.14 (at 120 to 180) | 0.68 (at 180 to 240) | 0.52 (104 elements) |
| `cal` | 240 to 480 | 2.2 to 3.5 | 1.35 | 1.25 | 3.21 (at 360 to 420) | 1.50 (at 420 to 480) | 1.46 |
| `cal` | 480 to 720 | 3.9 to 5.2 | 2.97 | 3.10 | 5.89 (at 600 to 660) | 2.41 (at 660 to 720) | 3.30 |
| A, level 1 | 834 to 858 | 2.7 to 3.1 | 1.73 | 1.80 | 2.21 | 1.99 | 1.9 (434 to 634) |
| A, level 2 | 2,526 to 2,550 | 8.4 to 8.7 | 5.53 | 5.50 | 7.43 | 6.52 | 5.9 (2,112 to 2,512) |
| A, level 3 | 5,052 to 5,076 | 16.6 to 16.9 | 14.6 | 15.7 | 19.1 | 17.0 | 11 to 13 (4,218 to 4,618) |
| A, level 4 | 5,076 to 5,100 | 16.9 to 17.3 | 15.9 | 13.8 | 17.3 | 19.2 | 13.0 (4,636 to 5,036) |

Samples: 6 lines per kind per level in A and T, 60 per bay in `cal` for bolt groups and welds, 7 to 8
for beams and plates. `load1` was 14 to 23 during the levels 3 and 4 of A, 7 to 8 during level 2.

Least squares over every line, `dt = c + s * MB`:

| Kind | Lines | s (s per MB) | r2 | Also |
|---|---|---|---|---|
| `create-member` | 76 | 0.92 (0.77 in the rows alone, r2 0.99) | 0.97 | |
| `create-plate` | 79 | 0.89 (0.71 in the rows alone, r2 0.97) | 0.91 | |
| `array-linear` | 25 | 0.80 | 0.96 | plus 0.84 s per array |
| `create-bolt-group` | 210 | 1.12 (1.46 in `cal`, 1.13 in A) | 0.94 | plus 8 to 15 ms per line already drafted in the batch |
| `create-weld` | 210 | 1.05 (0.53 in `cal`, 1.16 in A) | 0.94 | |

Per object the same lines read 2.1 to 3.1 ms in A (3.4 KB per object) and 6.5 to 10 ms in `cal`
(7.7 KB per object): the bytes explain the difference between the two stores better than the count
does. The single-kind stores agree: 835 plates 1.84 s, 2,501 plates 4.91 s (0.70 to 0.79 s per MB),
835 beams 1.90 s (0.65 s per MB).

By count, against the 0.85 ms per element of the table of issue 851: 2.1 to 3.1 ms per array-copied
part here and 6.5 to 10 ms per object of the mixed store, two and a half to twelve times more.

### Measure 2: `batch-commit`

| Batch | Commands | New objects | Store at | Commit |
|---|---|---|---|---|
| rows of A | 2 to 5 | 416 to 418 | 418 to 5,050 | 2.1 to 5.9 s (about 0.9 ms per object in the store) |
| samples of A | 6 to 12 | 6 to 12 | 834 to 5,100 | 0.4 to 5.5 s |
| `cal` | 17 to 60 | 60 to 120 | 1 to 720 | 0.6 to 3.5 s |

### Measure 3: bytes per object (from the layer totals before and after each commit)

| Object | `authored.usda` | its derived layer | `derived/geometry.usda` | Total |
|---|---|---|---|---|
| beam, array copy | 1,470 B | 1,950 B | 0 (shares the mesh of its source) | 3.4 KB |
| plate, array copy | 1,430 B | 1,319 B | 0 | 2.75 KB |
| beam, by its own line | 1,440 B | 640 B | 7,100 B | 9.2 KB |
| plate, by its own line | 1,440 B | 2,631 B | 0 | 4.1 KB |
| fillet weld | 1,217 B | none | none | 1.2 KB |
| two-bolt group (M20, holes generated) | 10,100 to 10,500 B | +8,586 B on its beam's layer | 27,000 B per holed beam mesh of a new digest | 19 to 46 KB |
| fixed per store | | | about 550 KB (profile section, fastener solids per bolt length) | |
| per layer | | | 49 B in `derived.usda` | |

Where the bytes of a bolt group are: four hole polygons of 36 vertices written with 16 digits (about
2 KB each, `steel:mhole:pointsMm` and the plate's holes) and the group itself; the mesh of the beam
with its holes, 27 KB against 7 KB without. Holed meshes of identical joints got 18 distinct digests
for 60 beams in `cal` and 7 for 7 in the samples of A, so `derived/geometry.usda` grows by 0 to 27 KB
per bolted beam.

Store A at 5,100 objects: `authored.usda` 7.55 MB, per-element layers 8.46 MB, geometry 1.03 MB,
layer list 0.25 MB: 17.3 MB.

### Measure 4: journal (`ledger/outcomes.log`)

| Commit | Growth |
|---|---|
| a row of A (416 to 418 new layers) | 27.9 to 28.0 KB |
| 12 lines of the samples | 1.6 KB |
| 6 bolt groups (no new layer) | 1.57 KB |
| 6 welds (no new layer) | 0.72 KB |
| A after 30 revisions at 5,100 objects | 0.36 MB |

65 B per new layer and about 720 B per commit, with the delta intents of PR 892. Not measured here:
the same commits without PR 892; the thread of issue 865 carries `910 + 65n` for a one-process write.

### Measure 5: reads (seconds; bytes of the reply)

| Read | 834 objects | 2,526 objects | 5,100 objects |
|---|---|---|---|
| `open-revision` | 0.15 to 0.29; 138 KB | 0.69; 414 KB | refused (0.6 to 1.4) |
| `definitions` | 0.9 to 1.2; 82 KB | 3.6; 116 KB | 9.0 to 9.9; 165 KB |
| `definitions --limit 20` | 1.0 to 1.2; 82 KB | 3.5; 116 KB | 10.2 to 11.8; 165 KB |
| `inspect-elements`, first page of 20 | 0.9 to 1.3; 47 KB | 3.4; 48 KB | 9.2 to 9.5; 48 KB |
| `inspect-elements`, whole | refused; 0.8 to 1.1 | refused; 2.8 | refused; 8.2 to 9.7 |
| `inspect-revision-outcome --op-id` | 0.011; 250 B | 0.024 | 0.03 |
| the whole store by pages of 50 | | | 102 pages, 742 s, 11.8 MB (7.3 s per page) |

On the mixed store `cal` (720 objects): `open-revision` 0.14 to 0.18 s (60 KB), `definitions` 2.9 to
3.6 s (74 KB), a page of 20 elements 2.8 to 2.9 s. `load1` was 14 to 18 during the reads at 5,100.
Every read but the last loads the whole store first: its time is the time to parse the layers.

### Measure 6: checks

| Store | Topology | `check-model` |
|---|---|---|
| S0, 834 parts | every plate rests on its beam (417 pairs) | 2.0 to 2.6 s; 80 KB |
| Pg at 2,502 parts | 20 mm gap, no contact | 3.7 to 4.8 s; 236 KB |
| A at 2,526 parts | resting, 1,263 pairs | 7.1 to 7.8 s; 238 KB |
| `cal`, 720 objects | 180 two-bolt groups, 180 welds, resting | 10.7 to 11.2 s; 81 KB |
| A at 5,076 objects | resting, about 2,500 pairs | refused after 16 to 20 s: the reply exceeds the budget |

About 2.6 ms per touching pair (arithmetic on the two stores at 2,500 parts).

| One write in its own process at 5,100 objects (`create-member`) | Wall |
|---|---|
| checks summary off | 14 to 16 s (26 to 28 s under `load1` 16 to 18) |
| checks summary on | 22 to 24 s; the reply carries the counts (3.6 KB) |

### Measure 7: views

| Store | Elements | `export-view` | `screenshot-view` | Window, first refresh (`--perf-run load`) | Frame offscreen |
|---|---|---|---|---|---|
| A | 5,058 | 8.5 to 8.7 s; 4.50 MB; 64 meshes | 22 to 25 s | 12.9 to 14.2 s (process 13.2 to 15.0 s) | 6 to 7 ms; 342,000 triangles |
| S0 | 834 | 1.0 s; 566 KB | 4.1 s | 2.9 s | 1.2 ms |
| X, own elements | 72 | 0.13 to 0.14 s | 0.5 s | 0.42 to 0.59 s | 0.4 to 0.6 ms |
| B, four connected sections | 48 | 0.11 to 0.15 s; 44 KB | 0.4 to 0.6 s | 0.27 to 0.46 s | 0.4 to 0.9 ms |

Per element to the first refresh: 3.5 ms at 834, 2.6 to 2.8 ms at 5,058. Connected elements draw at
the price of own elements at the only size the caps allow (48 and 72 elements): too small to scale.

### Measure 8: members and cuts in bulk

| Operation | Store | Wall |
|---|---|---|
| `import-ifc`, 273 beams | empty | 3.4 to 4.2 s (5 parts): 12 to 16 ms per beam |
| `import-ifc`, 273 beams | A at 5,100 to 6,465 | 17.6 to 22.3 s: 64 to 82 ms per beam |
| `array-linear`, 200 parts | A at 4,218 to 5,036 | 11 to 14 s: 55 to 71 ms per part |
| `create-plate`, own process | A at 5,100 | 15 to 20 s |
| `cut-by-part`, a beam as the tool | A at 5,100 | 12.2 to 13.7 s (3 runs) |
| `export-ifc`, 273 beams | `bank` | 0.27 to 0.64 s |

`import-ifc` admits 511 beams by the footprint and about 300 by its 1 MiB of input; 273 was used.
A beam is 8 footprint entries (1.95 KB of layer, 1.49 KB authored).

## Walls met

| Wall | Evidence |
|---|---|
| A drafted line grows with the store | measure 1 |
| `open-revision` | answered at 3,384 objects (about 550 KB by its 164 B per layer) and refused at 3,802: `LIMIT_EXCEEDED`, "the reply exceeds the output budget". The list needs about 164 B and 19 tokens per layer; a reply holds 1 MiB and 65,536 tokens |
| `check-model` | answered at 2,526, refused at 5,076 |
| `inspect-elements` as a whole | refused from 834 objects; pages answer |
| `definitions --limit` | the same bytes as the unpaged listing at every size: the limit pages definitions, not their users |
| `connect-project` | at most 16 source layers per connection (`MAX_PINNED_LAYERS`) and 4 connections per store (`MAX_CONNECTIONS`), both in `crates/model/src/descriptor.rs`. All six sections of 834 parts refused; four of 12 parts connected in 0.11 to 0.14 s, the fifth answered "the connection registry is full" |
| a connection without a declared placement | created, listed, never drawn: `alignment: unknown`, `drawn: false`. With `--translation 0,0,0 --orientation 0,0,0,1` the four sections draw |
| the reply of a bolt group | lists every bolt group of the store and of the draft: 757 B each, a first reply of 94 KB at 600 objects. The budget ends near 900 groups (tokens) to 1,400 (text): arithmetic |
| the reply of a weld | lists every weld: 240 B each; the budget ends near 2,600 welds (tokens) to 4,300 (text): arithmetic |

## What this decides

**D1, the shape of the target store.** One store is the only layout that exists today, and it stops
at the reads (2,526 to 5,076 objects for `check-model`, 3,384 to 3,802 for `open-revision`) and at the
ceilings of a revision (5,000 to 10,000 objects of the proposed mix). Nothing measured favours one
store either: a write in it grows with its bytes.

**D2, the bulk path: confirmed, and first.** One prepare that creates 200 to 273 elements costs what
one line costs, 11 to 22 s at 5,000 objects. By that the 2,500 connections of the proposed store A
are 5 to 13 documents of 200 to 512 entries, 10 to 25 minutes (arithmetic: the per-entry cost of the
`import-elements` engine is not measured, its command is not on master; a document of 512 two-bolt
groups may reach the 120 s ceiling, since one group costs 0.17 s even in an empty store). Neither
per-entry drafting in one store (about 15 h) nor per-entry sections (about 2.5 h at six sections by
the same law, and no coordination store can hold six sections) comes near a target. Incremental
authoring is not the alternative to fund first: even at zero cost per existing object, 2,500 lines at
their cost in an empty store (0.17 to 0.50 s a group, 0.10 to 0.12 s a weld) are 6 to 13 minutes.

**D4, the reads above 3,400 objects: confirmed and wider.** `open-revision` as the proposal says, and
`check-model`, the reply of a bolt group, and the users of a definition.

**D5, the targets.** Restated per phase by measurement: the skeleton of 5,004 parts in 7.7 minutes;
the connections per entry: not a phase that can be scheduled; the view at 5,058 elements in 8.5
seconds to export and 13 to 14 to the first refresh. By arithmetic the array path alone brings
10,000 parts to about 28 minutes and 26,341 to about 2.7 hours, and the view to 68 to 74 seconds.

D3 (holes in rolled and inclined members) was not touched: every beam of the fixtures is straight
along X.

## Owner decisions

1. **The caps of a coordination store: 16 pinned layers and 4 connections.** Lift them for sections
   of hundreds of elements, or keep coordination stores small. Until they move, D1 has one answer.
2. **The ceilings of a revision against the bytes of a bolt.** Move 32 MiB per layer and 64 MiB per
   revision, slim what a bolt writes (holes as polygons of 36 vertices, 27 KB holed beam meshes per
   distinct digest), or both.
3. **The reads that stop between 2,500 and 3,800 objects.** Page `open-revision` (as D4 proposes),
   `check-model` and the reply of a bolt group; make `definitions --limit` page users.
4. **A measured store of the full mix, or the arithmetic.** The proposed 1,250 x 4 store costs about
   15 hours of the Mac; measures 1 to 3 carry arithmetic beyond 720 objects for bolt groups and welds.

## Traps met while building the fixtures

- A bolt through a flange seats its head on the outer face of the stack: the bearing points lie on
  it and the axis runs along the plane normal through the parts. A line on the inner face answers "a
  listed part is never clamped"; a shank through the web, "no standard length covers the grip".
- Beside the web, 25 mm from the axis of an IPE200 is refused ("a member hole record does not fit
  strictly inside a wall face": the root fillet); 30 mm with M20 is admitted. A 20 mm gap between the
  parts is accepted.
- `cut-by-part` in its own process needs `--project-id` and `--workspace-id` of the store: with the
  defaults it answers `NOT_FOUND`, "the element is not in the head revision", for an element that is
  in the head. The tool's prism runs along the tool's own axis, and the cut polygon must lie strictly
  inside the outline.
- `--plane` cannot be combined with `--translation`.
- `open-revision` was the driver's way to read a store's layers until it refused; the head's manifest
  on disk (`revisions/<sequence>`, then `blobs/<xx>/<digest>`) carries the same list.

## Files

- `logs/`: one JSONL file per run (`rows-A`, `samples-A`, `build-cal`, `reads-A`, `reads-A-final`,
  `views-A`, `views-B`, `check-c1`, `check-c2`, `summary-A`, `imports`, `cut-A`, `determinism`, ...):
  one record per line, process or commit, with `load1`; `run-A1.log` to `run-D.log` and
  `build-dist.log` are the raw outputs of the runs and of the build.
- `scripts/`: `bc850.py` (the session driver and the fixture builders), `measures.py` (measures 5 to
  8), `analyze.py`, `cost.py`, `lines.py`, `procs.py`, `replysize.py`, `revs.py`, `usdstat.py` (the
  tables), `chain1.sh` to `chain4.sh` (the runs), and the probes `cutprobe*.py`, `trybolt.py`.
  Python 3, standard library only; scratch tooling, never for the repository.
- `store-A-screenshot.png`: `screenshot-view` of store A at 5,058 elements (twelve rows 1.25 km long).
- The stores, the exported views and the five IFC files stayed in scratch (`<scratch>`,
  148 MB for store A) and are not part of the artifacts.
