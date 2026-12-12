# USA profile pack: L shapes of ASTM A6/A6M-05a as the Nucor-Yamato catalog rolls them

Date: 2026-12-12. Status: the third slice of the USA profiles (fork issue #708), the L shapes
the two earlier slices left out. The owner decision of 2026-12-11 settles what the S and C
slice named as the slice's blocker: the L designations adopt the metric names of the
Nucor-Yamato Structural Shapes catalog, which permits reproduction with attribution (its
General Notes - 2: reproduced pages must be marked with the latest revision date and with
Nucor-Yamato Steel Company as the source). Nothing is reproduced; the source and its revision
dates are named in `ATTRIBUTION.md` and in the library's own metadata, as the sentence asks.

## The owner decision and what it changes

The W, HP, S and C rows are named in the EDI inch form the standard's annex prints, and the
S and C note records why the L shapes waited: the inch sizes print fractional thicknesses
(`L8 X 8 X 1-1/8`) and the designation form needed its own decision. The decision names the
form: the catalog's metric names, spaces dropped (`L203x203x28.6`), the lowercase `x`
separator the catalog's size list and metric pages print. Three roles follow from one
catalog being the designation source:

- **Designations.** Every designation is the catalog's metric name byte for byte, the
  printed trailing zero of `19.0` included. The library has no aliases: the inch form
  (`L8X8X1`, `L8x8x1`), an uppercase-`X` spelling (`L203X203X28.6`) and the bare number
  (`L203x203x19`) resolve to nothing.
- **Availability.** Catalog availability is the availability filter, the owner decision's
  own word. The catalog rolls three angle groups — L 8 x 8, L 8 x 6 and L 8 x 4 — and its
  size list (stamped March 2024) carries nineteen L rows. Every other size and thickness of
  the annex's tables A2.7 and A2.8 (L 152 x 152, L 178 x 102, the 11.1, 9.5, 7.9 and 4.8 mm
  thicknesses and the rest) stays `NOT_FOUND`.
- **Provenance.** `steel:profile:standard` stays `ASTM A6/A6M-05a` on every row: the
  declared edition of the values, exactly as in the two earlier slices. The catalog is the
  designation, availability and radius source, not the declared standard.

## Sources

| Source | Edition or revision | Where | Retrieved | Role |
|---|---|---|---|---|
| ASTM A6/A6M-05a, Annex A2, tables A2.7 (equal legs) and A2.8 (unequal legs) | approved 1 September 2005 | <https://www.holapl.com/wp-content/uploads/2025/06/ASTM-A-6-A-6M-05a.pdf> (a scan with a text layer) | 2026-12-11 | the declared edition: every shipped value (mass, area; the legs and thickness of the designation) |
| ASTM A6/A6M-05, Annex A2 | approved 1 April 2005 | <https://www.womicsteel.com/uploads/ASTM-A-36A-36M_Standard-Specification-for-Standard-Specification-for-General-Requirements-for-Rolled-Structural-Steel-BarsPlates-Shapes-and-Sheet-Piling.pdf> (the typeset text) | 2026-12-11 | the second reading of every row |
| Nucor-Yamato Steel Company, Structural Shapes | cover and general notes dated April 2023; the section-size list and the dimension pages are stamped March 2024 | <https://nucoryamato.com/staticdata/catalog.pdf> | 2026-12-11 | the designations (its metric names), the availability filter (its size list and angle pages), the fillet radius R, and the row cross-check (its metric angle page) |

The same two public copies of the standard that carried the W, HP, S and C rows carry the L
tables, and they agree value for value on all nineteen rows this pack ships (mass and area;
the legs and thickness live in the designation itself). The catalog's metric angle page
(dimension page for the 203 x 203, 203 x 152 and 203 x 102 groups) equals the standard's SI
values row for row: the area and the mass per metre agree on all nineteen, and the printed
thickness is the designation's own third token.

## The theoretical-radius caveat

The standard prints no radius for angles. The catalog's fillet radius R carries, and its
General Notes - 6 state, in the sentence this pack records: "The fillet radius used in
calculating T, k and k1 is the theoretical radius used by Nucor-Yamato Steel Company and may
vary from those of other producers." Every shipped radius is that theoretical radius: R = 16
mm on all seven 203 x 203 rows and R = 13 mm on the 203 x 152 and 203 x 102 rows (the
catalog's metric pages; the inch page prints 0.625 and 0.500 in for the same groups). A
model built on a row of this pack carries Nucor-Yamato's theoretical root corner, and the
corner of another producer's rolled angle may differ.

One print corruption is read around: the metric page's R cell of L203 x 203 x 22.2 prints a
stray `s` (and its k distance cell a spreadsheet error) — the only blemish on the page. The
same catalog's inch page prints R = 0.625 in for all seven L 8 x 8 rows, x 7/8 included, so
the row carries 16 mm like the rest of its group. The second reading of the same catalog for
the same shape is not a derived or interpolated value; the corrupted cell and the inch-page
reading are named here, in `ATTRIBUTION.md` and in the library test.

## What ships

`environments/usa/profiles-astm-a6-l.usda`: 19 entries, seven equal-leg rows (L203x203x28.6
to L203x203x12.7) and twelve unequal-leg rows (L203x152x25.4 to L203x152x12.7,
L203x102x25.4 to L203x102x12.7), each an `angle` row carrying
`steel:profile:standard = "ASTM A6/A6M-05a"`.

- **Family.** The model's `angle` family (`h, b, t, r`), in `section.rs` from the first
  scope on and until now carried only by the blank environment's examples: no new family,
  no new parameter. `h` is the long leg, `b` the short one, the designation's own token
  order; the test derives the legs and thickness from each designation and pins them
  against the stored values, so the metric name is the geometry.
- **Values.** Legs and thickness are the designation's tokens; the area and the mass per
  metre are the standard's own SI column (A2.7: 10 800 down to 5 000 mm², 84.7 down to
  39.3 kg/m; A2.8 the rest). Nothing is converted and no rounding rule is BeamCraft's. The
  nominal mass is the reference field it always is; a member weighs from the catalogue area
  and the material density, as for every pack.
- **Radii.** The catalog's theoretical R, as the caveat above records. A sharp corner is
  never stored here: the catalog rolls all nineteen rows and places a radius on each.
- **No toe radius, no slope.** The `angle` family carries no toe radius and no leg-taper
  parameter, and no admitted source prints one for these rows (the catalog's symbols page
  defines R only). The uniform-thickness simplification the family makes is the pack's.

## The declared-area warning is expected here

Two of the nineteen rows warn — L203x102x14.3 (1.03 percent) and L203x102x12.7 (1.03
percent), the thinnest rows of the thinnest group. The standard's area is the real rolled
section's: its legs thin toward the toe and its toe corners are rounded, while the family
lays one uniform thickness at the nominal (heel) value and keeps a sharp toe. The closed
form therefore sits above the declared area on every row, and proportionally highest where
the legs are thinnest — just under one percent on L203x203x14.3 (0.99 percent, the widest
non-warning) and past it on the two 203 x 102 rows above. The owner decision of 2026-10-18
stands: a difference above one percent is a warning, never a refusal, and the quantities use
the declared catalogue area. The bound is 5 percent; the tests pin the count (2), the two
designations and the widest non-warning row.

## What stays NOT_FOUND, and why

- **Every L size or thickness outside the catalog** — the annex's remaining tables (L 152 x
  152 and the other equal legs from L 152 down, L 178 x 102 and the other unequal legs, the
  thinner thicknesses of the three rolled groups): catalog availability is the availability
  filter, and the catalog does not roll them.
- **The inch designations** (`L8X8X1`, `L8x8x1`) and every other spelling of a shipped row:
  the owner decision names the catalog's metric form; the library has no aliases.
- **M and MC shapes** (tables A2.3 and A2.6): the source gap the S and C note records —
  neither the standard nor the catalog prints their per-row inner-flange slope — unchanged
  by this slice (out of scope here, blocked separately like HSS and fasteners).
- **HSS and pipe, tees, double angles**: not in Annex A2; no admitted source (unchanged).
- **The 27 shapes of newer editions** of the standard: the W and HP note's edition-bump
  path covers them (unchanged).

**Edition-bump path.** As before: a newer openly readable edition of the standard enters as
its own pack under the standing pack discipline and never edits these rows in place.

## Verification

- Two independent public copies of the standard (a typeset text and a scan) agree on all
  nineteen rows the catalog rolls, in both unit columns, and the inch↔SI unit ratios close
  on every row (area within the SI column's rounding; 16.7 in² = 10 774 mm² against 10 800,
  the column's own rounding).
- The catalog's metric angle page equals the standard's SI values on all nineteen rows
  (area and mass row for row), and its thickness column is each designation's third token.
  Its size list settles the rolled set: three groups, nineteen rows, no others.
- The corrupted R cell and its inch-page reading are named in the note, `ATTRIBUTION.md`
  and the test.
- `beamcraft-commands`
  `library::tests::the_shipped_usa_l_library_reads_with_every_entry_admitted`: every entry
  admitted, both leg kinds with their full assortments, the designation↔geometry token
  identity, the radii split, spot values, the warning count and bound, the nominal mass
  against the area, and the refused designations (inch form, other spellings, non-catalog
  sizes and thicknesses).
- `beamcraft-cli` `tests/usa_environment.rs`: the listing of three profile libraries on two
  pages with provenance, the L rows and their warning on named designations, and a project
  created from the environment resolving an unequal-leg beam and the thinnest 203 x 102
  column through the project copy while the inch form, a non-catalog size and a non-catalog
  thickness stay refused.

## Not in this slice

- **M and MC shapes**: a source that prints their per-row slope, or an owner convention
  declaring one, reopens them.
- **HSS and pipe, tees, double angles; fasteners beyond the shipped RCSC set; the 27 shapes
  of newer editions**: as the earlier notes record.
- **The 36 angle rows of tables A2.7 and A2.8 the catalog does not roll** stay out with the
  same availability rule; a pack that admits another producer's angle catalog reopens them
  under their own decision.
