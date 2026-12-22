# USA profile pack: MC shapes of ASTM A6/A6M-05a as the Nucor-Yamato catalog rolls them

Date: 2026-12-15. Status: the fourth slice of the USA profiles (fork issue #708), the
miscellaneous channels (MC) the three earlier slices left out. The owner decision of
2026-12-15 reopens what the S and C note recorded as the blocker: neither the standard nor
the admitted catalog printed the MC rows' inner-flange slope, and the 2026-11-25 decision
held the shapes until "a source that prints their slope, or an owner convention declaring
one" landed. The decision admits the Nucor-Yamato Structural Shapes catalog for the MC
shapes exactly as the 2026-12-11 decision admitted it for the L shapes — the metric names,
the availability filter and the radius — and declares the slope convention: the rows ride
the model's parallel-flange `channel` family, and the slope no admitted source prints is
not carried.

## The owner decision and what it changes

The L decision's three roles carry over one catalog at a time:

- **Designations.** Every designation is the catalog's metric name byte for byte, with the
  spaces dropped (`MC460x86`), the lowercase-`x` form its size list and metric pages print.
  The library has no aliases: the inch form (`MC18X58`, `MC18x58`), an uppercase-`X`
  spelling (`MC460X86`) and a trailing zero the print does not carry (`MC460x86.0`) resolve
  to nothing.
- **Availability.** Catalog availability is the availability filter. The catalog rolls
  three MC groups — MC 18, MC 13 and MC 12 — and its size list (stamped March 2024) carries
  thirteen MC rows. Every other row of the annex's table A2.6 (MC 250, MC 230, MC 200,
  MC 180, MC 150, MC 100, MC 75 — twenty-six rows) stays `NOT_FOUND`.
- **Radius.** The root radius is the catalog's fillet radius R: 16 mm on every MC460 row
  and 13 mm on the MC330 and MC310 rows (the metric pages). The General Notes - 6 caveat
  the L note records stands: R is "the theoretical radius used by Nucor-Yamato Steel
  Company" and "may vary from those of other producers". The toe stays sharp: no admitted
  source prints a toe radius, exactly as in the S and C slice.

The slope convention is the new part. The catalog's general notes state, in the sentence
this pack records: "The inside flange surfaces of S and C shapes have approximately a
16-2/3 % slope. The slope of the inside flange surfaces of MC shapes varies." No admitted
source prints a per-row slope value, and the pack discipline forbids entering a value
invented for the row. The S and C rows ride the `tapered_c` family on the strength of the
"approximately 16 2/3 percent" the standard's terminology prints for them (sections 3.1.2.5
and 3.1.2.7); that print does not cover MC, and the catalog's own sentence contradicts a
uniform slope. The convention therefore declares the slope away rather than inventing it:
the rows carry the `channel` family, whose parameter list (`h, b, tw, tf, r`) has no slope
at all, and the missing inclination is the simplification the family makes — the same
pattern as the L rows, which keep a sharp toe because no admitted source prints a toe
radius. The declared-area bound absorbs it: with the SI column's thickness the mean flange
thickness, the missing slope is area-neutral to first order, and every row's closed form
sits within the one-percent bound (below).

## Sources

| Source | Edition or revision | Where | Retrieved | Role |
|---|---|---|---|---|
| ASTM A6/A6M-05a, Annex A2, table A2.6 ("MC" Shapes) | approved 1 September 2005 | <https://www.holapl.com/wp-content/uploads/2025/06/ASTM-A-6-A-6M-05a.pdf> (a scan with a text layer) | 2026-12-14 | the declared edition: every shipped value (depth, width, thicknesses, area, mass) |
| ASTM A6/A6M-05, Annex A2 | approved 1 April 2005 | <https://www.womicsteel.com/uploads/ASTM-A-36A-36M_Standard-Specification-for-Standard-Specification-for-General-Requirements-for-Rolled-Structural-Steel-BarsPlates-Shapes-and-Sheet-Piling.pdf> (the typeset text) | 2026-12-14 | the second reading of every row |
| Nucor-Yamato Steel Company, Structural Shapes | cover and general notes dated April 2023; the section-size list and the dimension pages are stamped March 2024 | <https://nucoryamato.com/staticdata/catalog.pdf> | 2026-12-14 | the designations (its metric names), the availability filter (its size list and MC pages), the fillet radius R, and the row cross-check (its metric MC page) |

The same two public copies of the standard that carried the W, HP, S, C and L rows carry
table A2.6, and they agree value for value on all thirty-nine of its rows — and on all
thirteen this pack ships. The catalog's metric MC page equals the standard's SI column row
for row on every shipped row: depth, width, web and flange thicknesses, area and mass agree
throughout (the page's own T, k and k1 distances are derived AISC-method values and are not
carried). Unlike the angle rows, the designation's depth token is the nominal depth the
metric name prints (460, 330, 310), not the SI column's printed depth (457, 330, 305):
the stored `h` is the standard's own value, and the mass token is the row's nominal mass.

## What ships

`environments/usa/profiles-astm-a6-mc.usda`: 13 entries in three groups, each a `channel`
row carrying `steel:profile:standard = "ASTM A6/A6M-05a"`:

- **MC460** in four masses (86, 77.2, 68.2, 63.5 kg/m), fillet radius R = 16 mm;
- **MC330** in four masses (74, 60, 52, 47.3), R = 13 mm;
- **MC310** in five masses (74, 67, 60, 52, 46), R = 13 mm.

- **Family.** The model's `channel` family (`h, b, tw, tf, r`): no new family, no new
  parameter, exactly the admission the L slice recorded for the `angle` family. The SI
  column's `tw` and `tf` are the family's own parameter names.
- **Values.** Depth, width, thicknesses, area and mass are the standard's own SI column,
  re-entered by hand as our own data. Nothing is converted and no rounding rule is
  BeamCraft's. The nominal mass is the reference field it always is; a member weighs from
  the catalogue area and the material density, as for every pack.
- **Radii.** The catalog's theoretical R, as the caveat above records; the toe sharp.
- **No slope.** The `channel` family carries no slope parameter, and no admitted source
  prints one for these rows; the catalog's own sentence (quoted above) is the reason the
  rows do not carry the S and C rows' 16 2/3 percent.

## The declared-area warning fires on none of the rows

The parallel-flange closed form with the catalog radius agrees with every declared area
inside the one-percent bound: the widest differences are MC330x47.3 and MC310x52 at about
seven tenths of a percent, with MC460x86 third (the mean-thickness neutrality above), and
the tests pin the empty warning list and every row's values. The owner decision of
2026-10-18 stands: a difference above one percent would warn, never refuse; none does
here.

## What stays NOT_FOUND, and why

- **The M shapes** (table A2.3): the catalog rolls none of them — its size list carries no
  M group at all — so under the same availability filter every M row of the annex stays
  out. The S and C note's slope blocker never had to be answered for them.
- **The 26 rows of table A2.6 the catalog does not roll** (MC 310 X 15.8, the MC 250,
  MC 230, MC 200, MC 180, MC 150, MC 100 and MC 75 groups): catalog availability is the
  availability filter.
- **The inch designations** (`MC18X58`, `MC18x58`) and every other spelling of a shipped
  row: the decision names the catalog's metric form; the library has no aliases.
- **HSS and pipe, tees, double angles**: not in Annex A2; no admitted source (unchanged).

**Edition-bump path.** As before: a newer openly readable edition of the standard enters as
its own pack under the standing pack discipline and never edits these rows in place.

## Verification

- Two independent public copies of the standard (a typeset text and a scan) agree on all
  thirty-nine rows of table A2.6, and on all thirteen the catalog rolls in both unit
  columns.
- The catalog's metric MC page equals the standard's SI column on all thirteen shipped rows
  (depth, width, both thicknesses, area, mass row for row), and its size list settles the
  rolled set: three groups, thirteen rows, no M group.
- The catalog's general notes sentence about the MC slope, and the General Notes - 6
  theoretical-radius caveat, are quoted in this note, `ATTRIBUTION.md` and the library
  metadata.
- `beamcraft-commands`
  `library::tests::the_shipped_usa_mc_library_reads_with_every_entry_admitted`: every entry
  admitted; the family and its five parameters with no slope token; the mass-token
  identity; the radii split (16 on MC460, 13 on the other groups); the values of every row
  pinned against the printed SI column; the empty
  warning list; the nominal mass against the area; the refused designations (inch form,
  other spellings, non-catalog sizes, M shapes, the bare token).
- `beamcraft-cli` `tests/usa_environment.rs`: the listing of four profile libraries (376
  entries, two pages) with provenance; the MC rows and their null warnings on named
  designations; a project created from the environment resolving the heaviest MC column
  through the project copy, with the inch form and a non-catalog size refused.
- Full recorded gate (format, clippy, nextest, doctests, docs) — see the receipt in the PR.

## Not in this slice

- **The M shapes**: the catalog rolls none; a pack that admits a source printing an M
  assortment and the slope reopens them under their own decision.
- **HSS and pipe, tees, double angles; fasteners beyond the shipped RCSC set; the 27 shapes
  of newer editions**: as the earlier notes record.
