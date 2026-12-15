# Canada profile pack: the four W sizes the Nucor-Yamato catalog marks CSA

Date: 2026-12-15. Status: the second slice of the Canada profiles. The first slice
([canada-astm-a6-profiles.md](canada-astm-a6-profiles.md)) shipped the full A6/A6M-05a
assortment and deferred a producer availability filter "until a Canadian producer's public
catalogue is admitted as a cross-check". This slice admits the availability fact from a
source that already sits inside the project's permitted set: the Nucor-Yamato Structural
Shapes catalog, the radius source of the USA and Canada packs, which permits reproduction
with attribution (its General Notes - 2) and which prints, rolls and marks four W sizes for
CSA G40.21 — the Canadian steel the catalog's own grade list names as 50A, 50AT, 50W and
50WT (350A, 350AT, 345WM and 345WMT). The maintainer decision of 2026-12-13 on the regional
policy issue (upstream #882) directs the frame this slice lands in: BeamCraft builds its own
regional environments, the kernel stores millimetres, the USA and Canada catalogs stay
separate, and every catalog is entered by hand from verified sources.

## Sources

| Source | Edition or revision | Where | Retrieved | Role |
|---|---|---|---|---|
| Nucor-Yamato Steel Company, Structural Shapes | cover and general notes dated April 2023; the section-size list and the dimension pages are stamped March 2024 (the rows read here sit on pages 23, 24, 27 and 28) | <https://nucoryamato.com/staticdata/catalog.pdf> | 2026-12-15 | the designations (the CSA metric names and their EDI inch names), the availability filter (the CSA marking of its size list and dimension pages), the values (its metric dimension pages), and the root radius |

The catalog is a single document that prints each of the four rows three ways: on its
section-size list (inch name, metric name and a `CSA` footnote), on its inch dimension page
(inch name, `CSA` in the prime-section-group cell) and on its metric dimension page (metric
name, the same `CSA` cell, the SI values). The inch and metric pages of the same catalog are
the two readings of every value below; they agree cell for cell except the two one-tick
print divergences recorded under "Values". Nothing of the catalog is reproduced; the pack
carries facts, and the source and its revision dates are named in `ATTRIBUTION.md` and in
the library metadata, as the permission sentence asks.

## The four rows

| Metric designation | Inch alias | A mm² | d mm | tw mm | bf mm | tf mm | R mm | kg/m |
|---|---|---|---|---|---|---|---|---|
| W610x91 | W24X61 | 11 500 | 598 | 9.7 | 227 | 12.7 | 30 | 91 |
| W610x84 | W24X56 | 10 600 | 596 | 9.0 | 226 | 11.7 | 30 | 84 |
| W460x67 | W18X45 | 8 570 | 454 | 8.5 | 190 | 12.7 | 15 | 67 |
| W460x61 | W18X41 | 7 660 | 450 | 8.1 | 189 | 10.8 | 15 | 61 |

These are the only W sizes the catalog marks CSA: the size list footnotes exactly these four
pairs with `* CSA`, and no other row of its W assortment carries the marker on either the
inch or the metric dimension pages. The marking is the availability filter, the same role
the catalog plays for the USA L pack. The four sections belong to the current ASTM A6/A6M
assortment — the catalog's size list columns are headed "A6 Section Size" and "A6M Section
Size (metric)", and its general notes state that its weights are calculated from the
theoretical dimensions the current standard publishes, at 7850 kg/m³ — but all four are
among the twenty-seven W and HP shapes of editions newer than A6/A6M-05a that the USA pack's
note records (W18X41, W18X45, W24X56 and W24X61), and the 05a tables the first Canada slice
declared carry none of them, under either name.

## Why the catalog is the declared source

The declared-edition discipline names the public copy the rows were read from. For these
four rows no openly readable copy of the standard exists (the newer editions sit behind
sign-up walls, as the USA note records), so the standard itself cannot be declared, and the
edition of the declared copy would be false: `ASTM A6/A6M-05a` does not print these rows at
all. CSA G40.21-13 is not an admitted copy either — it is a paid standard and no public
table of it was read; CISC, whose handbook designations equal these names, is barred by its
terms of use. The catalog is the admitted public copy: its permission sentence covers use
with attribution, and it prints every shipped value in SI. Every row therefore declares
`Nucor-Yamato Structural Shapes, March 2024` — the stamp of the metric pages the values
were read from — as its standard, and the library metadata carries the same provenance. A
newer openly readable edition of A6/A6M enters under the standing pack discipline in its own
slice and never edits these rows in place; the same is true of any admitted Canadian source.

## Values

- **Designations.** The metric names are the catalog's own print, spaces dropped and the
  lowercase `x` separator kept (the form Canadian practice prints, as the first slice's
  owner decision records). The inch names are the EDI form the catalog's inch pages and the
  USA pack spell. Every row ships twice — metric first, alias second — under the first
  slice's alias convention, so both names of a Canadian-market row resolve.
- **Values.** Depth, flange width, web and flange thickness and area are the metric
  dimension pages' own SI values, re-entered by hand. The mass per metre is the nominal SI
  mass of the designation, as in every pack. Nothing is converted and no rounding rule is
  BeamCraft's.
- **The two print divergences.** The catalog's inch and metric pages of the same row agree
  on every cell except two, each one tick of the SI column's own rounding: the web thickness
  of W460x67 prints 8.5 mm on the metric page and 0.340 in (8.6 mm) on the inch page, and
  the flange thickness of W460x61 prints 10.8 mm on the metric page and 0.430 in (10.9 mm)
  on the inch page. The metric page is the declared SI source, so the rows carry 8.5 and
  10.8; the divergences are named here, in `ATTRIBUTION.md` and in the library test.
- **Radii.** The catalog's fillet radius R — 15 mm on the W460 pair, 30 mm on the W610
  pair, the group radii the first slice's rows already carry. Its General Notes - 6 place R
  as the theoretical radius of Nucor-Yamato Steel Company, which may vary from those of
  other producers; no row ships a sharp corner.

## The declared-area warning is expected here, and wide

All four rows carry the D3 warning, and the two W610 rows sit past the five percent the USA
pack's rows stay under: W610x84 warns at 5.48 percent and W610x91 at 4.90, against W460x61
at 1.10 and W460x67 at 1.06. The cause is the one the first slice's test already names on
the same rolled series: the catalog's area column sits below the closed form of its own
printed dimensions at its own printed theoretical radius, because its areas are computed
from the current standard's dimensions with a smaller root fillet than the theoretical R it
prints. The shipped ASTM rows of the same W610x230 group carry the same tension — W610x101
warns at 4.31 percent (the USA pack's widest, pinned there), W610x113 to W610x153 sit
between 3.1 and 4.5 — and the two CSA rows extend the same trend by one step of flange
slenderness. The owner decision of 2026-10-18 stands: a warning, never a refusal, and the
quantities use the declared catalogue area. The tests pin the per-row differences.

## What stays NOT_FOUND, and why

- **The other twenty-three newer-edition shapes** (W14X808, W21X223 and the rest of the USA
  note's list): the catalog rolls and prints them, but it marks none of them CSA, so they
  are not Canadian-market rows of this pack; they stay out until an admitted source makes
  them shippable under the standing pack discipline (the USA edition-bump path for the
  standard side).
- **The A6M-named siblings** of the same sections (W460x60 = W18X40, W610x92 = W24X62 and
  so on): the first slice's pack carries them; this pack does not duplicate them, and the
  environment's one resolver answers a CSA-marked name from this library and an ASTM name
  from that one.
- **CISC-rounded mass spellings** (`W310x39` for the A6M `W310x38.7` and every other name
  that differs from the catalog's print): CISC is not an admitted source and no admitted
  source prints those strings; they resolve to nothing.
- **Every other spelling** of a shipped row: the capital-X form of a metric name
  (`W460X61`), the lowercase form of an inch alias (`W18x41`), spaced forms.

## Steel grades context

The CSA-marked marking is a steel-grade fact, and the steel side is already shipped: the
#702 material pack carries the CSA G40.20-13/G40.21-13 weldable grades, and a member built
on one of these rows takes its grade (`350W`) from the same environment's material library.
The catalog's Canadian grade list (50A, 50AT, 50W, 50WT with their 350A, 350AT, 345WM,
345WMT equivalents) is the availability context of the marking; no grade rows ship here.

## Verification

- The catalog's three prints of each row (size list, inch page, metric page) agree on the
  designation pairs and on every value except the two one-tick divergences above; the mass
  number of every metric designation equals the row's `massPerMeterKg`, and the nominal
  mass follows the declared area at 7850 kg/m³ within 1.5 percent (worst W460x61, 1.44).
- `beamcraft-commands`
  `library::tests::the_shipped_canada_csa_g4021_profile_library_reads_with_every_entry_admitted`:
  every entry admitted, 8 entries, the catalog as the declared standard on all rows, the
  two group radii with no sharp corner, the nominal-mass bound, all four rows warning with
  the per-group differences pinned, the full assortment in both designation forms, and the
  refused designations (the A6M siblings, the CISC spelling, the unmarked newer shapes and
  the wrong spellings).
  `the_shipped_canada_environment_admits_its_material_library` sees two profile sources in
  the environment's order and resolves a CSA-marked name and an ASTM name through the one
  lookup.
- `beamcraft-cli` `tests/canada_environment.rs`: the listing of two profile libraries with
  provenance over three pages (577 entries), the CSA rows with their values and warnings on
  named designations, and a project created from the environment resolving W460x61 (with
  the 350W grade of the same environment as its material) and the W24X56 alias through the
  project copy, while the CISC spelling, an unmarked newer shape and the wrong spellings
  stay refused.

## Not in this slice

- **The other twenty-three newer-edition W and HP shapes**: as above — an admitted source
  for the Canadian market (a Canadian producer's catalogue under route (b), or a readable
  edition of the standard) reopens them under their own decision.
- **HSS, tees, the Canadian bolt and hole rules, fasteners**: the earlier notes' deferrals
  stand unchanged.
- **A Canadian producer availability cross-check**: the first slice's deferral is
  answered by the catalog's CSA marking for these four rows; a cross-check of the wider
  assortment still needs an admitted Canadian source.
