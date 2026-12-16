# Canada fastener pack: the RCSC 2025 structural bolt set Canadian practice places

Date: 2026-12-15. Status: the fastener slice of the Canada pack (fork issue #709, scoped by
the maintainer verdict of 2026-12-13 on upstream #882: "Build BeamCraft's own regional
environments ... USA and Canada — build separate catalogs by manually entering nominal
dimensions from verified standards ... Record the source and edition for each series and
verify that the data can be distributed with BeamCraft").

## What ships, and why this content

`environments/canada/fasteners-rcsc-2025.usda`: the eighteen heavy hex structural bolt
rows of the public specification RCSC 2025 (June 5, 2025, boltcouncil.org) — ASTM F3125
Grades A325 (Group 120) and A490 (Group 150) in nine imperial sizes each, with their A563
heavy hex nuts, the RCSC 2025 standard hole per row and the contributor length grid. The
values are the USA pack's, value for value: the same admitted source re-entered, verified
row for row against the shipped USA fastener library (the precedent of the Canada profile
pack, which ships the USA pack's A6 W and HP rows value for value under its own
designations). The framing is Canadian: CISC, the Canadian institute of steel
construction, notes that new bolts comply with F3125 — the specification that consolidated
the former A325, A325M, A490 and A490M designations — so the F3125 imperial grades are the
bolt series Canadian structural practice places beside the metric one. Library id
`canada-rcsc-fasteners`; the environment lists it beside its profiles and its #702
materials.

## Sources

| Source | Edition | Where | Retrieved | Role |
|---|---|---|---|---|
| RCSC 2025, *Specification for Structural Joints Using High-Strength Bolts* | June 5, 2025 | <https://www.boltcouncil.org/files/2025RCSCSpecification.pdf> | 2026-11-24 (with the USA fastener slice) | every shipped value: Commentary Table C-2.1 head and nut dimensions, Table 3.1 standard hole |
| CISC, "ASTM F3125 — A New Bolt Standard" | current | <https://www.cisc-icca.ca/astm-f3125-new-bolt-standard> | 2026-12-15 | the Canadian-practice framing only (that new bolts comply with F3125); no value read from it |

The RCSC copy is all-rights-reserved; the pack answers as the USA pack answers — facts
only, re-entered by hand as our own data, no text or table copied (the fork admission of
2026-11-23).

## The one misprint the table carries

Table C-2.1's H1 cell of the 1-1/2 row prints `1 5/16` — a head far off the column's own
progression, which tracks five eighths of the nominal diameter within a sixty-fourth, and
off the 15/16 ASME B18.2.6 (the table's own footnote) prints for the same size; the
1-1/8 row beside it typesets its 11/16 plainly, so the column's reading is not in
question. The pack ships 15/16 in (23.8125 mm) — the reading the column pattern, B18.2.6
and the shipped inch series all support — and the misprint is named here, in the
`ATTRIBUTION.md` row and in the library test, the same read-around the L slice made for
its corrupted R cell.

## What stays NOT_FOUND, and why

- **The metric A325M / A490M series** (F3125 Grade A325M and A490M): their head and nut
  dimensions live in ASME B18.2.6, a paid ASME standard with no admitted public copy at
  the retrieval date — no row is invented from third-party transcriptions.
- **The CSA S16 hole table** (the Canadian standard's own clearance-hole values, including
  the metric ones): CSA Group is a paid standards publisher whose site terms deny reuse —
  licence doubt, so the pack carries the RCSC 2025 holes only and every row declares its
  own source.
- **Washers (ASTM F436)**: paywalled, deferred — as the USA pack records.
- **The F3125 Grade 144 rows** (A325's twin grade, the same dimensions) **beyond the
  shipped grades; oversize and slotted holes**: no model representation yet, as in the USA
  pack.

The impact of the S16 gap is one of bookkeeping, not geometry: for the imperial series the
RCSC 2025 standard hole is the hole Canadian practice drills with these bolts; the metric
series the S16 table also covers is not shipped at all. A later slice that admits a
verified public copy of the S16 table (or of B18.2.6) reopens both under their own
decision.

## Materials, and why nothing new ships there

The Canada materials already ship the complete weldable (W) category of CSA
G40.20-13/G40.21-13 (#702): 260W through 550W. The remaining categories of G40.21 — the
impact-tested (WT), atmospheric-corrosion-resistant (R, A, AT) and quenched-and-tempered
(Q, QT) grade rows — are carried by the same paid standard whose reuse terms already kept
the S16 table out; no admitted public copy prints them, so no row is added and the gap
stays recorded in the #702 note and in `ATTRIBUTION.md`.

## Verification

- Every canada row equals its USA pack sibling value for value (same tables, one
  re-entry): pinned by `library::tests::the_shipped_canada_fastener_pack_matches_the_rcsc_2025_tables`,
  the mirror of the USA pack's table test.
- The environment resolves a bolt through the project copy with no `--fastener-library`
  option naming any file, and the reply's lookup names the answering layer and library —
  `beamcraft-cli` `tests/canada_fasteners.rs`, the mirror of the USA fastener round.
- Full recorded gate — see the receipt in the PR.

## Not in this slice

- The metric bolt series, the S16 hole table, washers, oversize and slotted holes: as
  above, each reopening under its own decision.
- Canadian section series beyond the shipped A6 W and HP rows (the CISC handbook is
  licence-denied): as the #709 note records.
