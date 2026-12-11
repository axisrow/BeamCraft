# South Africa profile pack: the stocked UB and UC rows of EN 10365:2017

Date: 2026-12-11. Status: experimental slice; the second profile slice of the South Africa
pack (fork issue #714), after the IPE-and-SANS-50025 environment of 2026-11-23. It delivers
the series decision of 2026-12-11 (`docs/plan/decisions.md`), which adopted the direction the
2026-12-06 maintainer-thread comment recorded: keep the shipped IPE rows, add locally
verified UB and UC sizes first, treat PFC as a separate later slice, defer UBP until a local
assortment is verified, and retain SANS 50025:2009 as the material baseline.

## Problem

The `south-africa` environment shipped the IPE series only, and every UB, UC, UBP and PFC
designation of South African practice resolved as `NOT_FOUND` while the 2026-11-23 series
question stayed open. The question asked which generation the pack follows: the historical
BS 4 UB/UC designations, the EN re-designations, or both. The 2026-12-11 research pass on the
issue collapsed the fork: UB, UC, UBP, PFC and J are all EN 10365 series, so one declared
standard — the one the pack's IPE rows already declare — covers the families, and no «BS 4
origin» is needed for naming or admission. What remained to decide was the subset: EN 10365
publishes the complete series, but the direction's point is local reality, so the pack ships
the designations South African stockists actually list as stocked.

## Sources

| Source | Role | Retrieved |
|---|---|---|
| BS EN 10365:2017 (public text copy, ispolnitelnaya.ru) | the declared edition: every shipped dimension, area and mass (tables 7 and 8) | 2026-12-11 |
| ArcelorMittal Orange Book, UB and UC tables | dimension, area and root-radius cross-check | 2026-12-11 |
| British Steel universal beams datasheet | dimension and root-radius cross-check | 2026-12-11 |
| optimalbeam.com per-section pages | dimension and area cross-check | 2026-12-11 |
| EMSTEEL Heavy Sections catalogue, 2025 | the UB/UC range cross-check; its radii are the producer's own and do not ship | 2026-12-11 |
| Argon Steel stockist listing | the stocked subset (first source) | 2026-12-11 |
| Stewarts & Lloyds universal column and beam stock list (site upload 2020-03) | the stocked subset (second source) | 2026-12-11 |
| Macsteel Trading structural catalogue (site upload 2023-06) | the stocked subset (third source) | 2026-12-11 |

The declared edition's values come from the standard's own tables, read from the public
BS EN 10365:2017 text (incorporating corrigendum February 2017) and re-entered by hand as our
own data; no text or table is copied. The independent prints agree value for value on every
shipped dimension, area and mass: the Orange Book's UB table matches table 7 row for row
(including its areas), the British Steel datasheet matches the dimensions (its radii are the
producer's, see below), optimalbeam's per-section pages match the dimensions and areas, and
the EMSTEEL catalogue carries the same series with the producer's own radii and areas, exactly
as its IPE tables already did for the pack's first slice.

## Availability: the stocked subset, and how it was verified

The direction names «sizes verified against South African suppliers», so the row set is the
one the stockists list as stocked, verified against three independent South African sources
whose stocked sets agree row for row:

- **Argon Steel** (argonsteel.co.za/structural) lists twelve UB rows (203x133x25 through
  305x165x54 and 356x171x45) and eleven UC rows (152x152x23 through 254x254x132), each with
  its own dimension columns.
- **Stewarts & Lloyds** (stewartsandlloyds.co.za, the universal column and beam stock list of
  their Sections page, site upload 2020-03) lists the same rows plus UB 356x171x51/57/67,
  UB 406x140, UB 406x178, UB 457x191, UB 533x210, UC 254x254x167 and UC 305x305x97 through
  158, each marked with the stocked lengths (6 m to 13 m).
- **Macsteel Trading** (macsteel.co.za, the structural catalogue of their downloads page, site
  upload 2023-06) lists exactly the Stewarts & Lloyds stocked set and nothing else, with
  matching masses and dimensions.

The pack ships that union minus the rows no source marks as stocked: the Stewarts & Lloyds
rows from UB 610x229 up are listed «ON REQUEST» for every length and Macsteel flags
UC 305x305x198 as needing a branch confirmation, so both stay out — the same treatment the
first slice gave ArcelorMittal South Africa's «non-standard — available on enquiry» rows.
The result is forty-eight rows: thirty-one UB (203x133x25, 203x133x30, 254x146x31/37/43,
305x102x25/28/33, 305x165x40/46/54, 356x171x45/51/57/67, 406x140x39/46, 406x178x54/60/67/74,
457x191x67/74/82/89/98, 533x210x82/92/101/109/122) and seventeen UC (152x152x23/30/37,
203x203x46/52/60/71/86, 254x254x73/89/107/132/167, 305x305x97/118/137/158). A designation
outside that list — an EN 10365 row no South African stockist names, a heavier or lighter
mass of a stocked group — is `NOT_FOUND`, never a near match. The stockists' dimension
columns are an availability check, not a value source: they follow the older handbook prints
and differ from the standard's values by up to 0.3 mm on some rows (Macsteel's UB 533x210x92
even carries a 522.1 mm height that is a print slip), so the standard's values ship.

## What ships

`environments/south-africa/profiles-en-10365-ub-uc.usda`: forty-eight entries, each an
`i_shape` row carrying `steel:profile:standard = "EN 10365:2017"`, linked into the
environment beside the IPE library. The designations are the standard's serial form without
spaces (`UB254x146x31`, `UC254x254x73`), the form the first slice's refusals already
anticipated and the packs' shared convention (`IPE300`, `W310x60`).

- **Designations.** EN 10365 table 7 and table 8 names: serial size plus the nominal mass the
  designation prints, while the row's `massPerMeterKg` is the table's own G value (the
  designation mass 31 of `UB254x146x31` carries the printed 31.1).
- **Values.** Depth, width, web thickness, flange thickness, area and mass are table 7 and
  table 8 values at the standard's own rounding, nothing converted. The masses are the
  standard's own, and the standard states it calculates them at 7850 kg/m3 — the density the
  pack's material rows already declare — so the declared mass tracks the declared area within
  0.13 kg/m over the whole set (the tests bound it at 0.55).
- **Root radius.** EN 10365 clause 5 leaves the radii to the manufacturers and prints none,
  so every row carries the radius reproducing its published area — the convention the
  `europe` pack's HL rows already use. What the producer prints say about that choice:
  - *UB rows.* The solved values (7.4 to 12.9 mm) track both prints closely: British Steel's
    UB datasheet prints 7.6 to 12.7 mm by serial-size group and the Orange Book prints
    8.0 to 13.0 mm per row — the solved extremes fall within 0.3 mm of a print on both ends.
  - *UC rows.* The Orange Book prints 8.0, 10.0, 13.0 and 20.0 mm by group. The solved values
    (7.2 to 15.3 mm) sit within 0.8 mm of the 152, 203 and 254 groups' prints; the 305
    group's 20.0 mm print disagrees with the same table's own area column — a 20 mm root
    reproduces about 125 cm2 where the published area of UC 305x305x97 is 123.4 cm2, which a
    15 mm root reproduces exactly — so there the published area governs and no producer
    radius ships.
  - By construction the D3 declared-area check stays at or under 0.02 percent on every row
    and no `declared_area_warning` fires; the shipped radii are exact for the D3 closed form
    and approximate against any real roll, which is what «the radius reproducing the
    published area» means.
- **Not carried.** The UBP bearing-pile series (deferred until a local assortment is
  verified), the PFC channels (the next slice; the 2026-12-06 comment's PFC 200x75 divergence
  from the UK print is exactly why they are not aliased in), the IPEAA sections (a distinct
  section of the same nominal size whose mass is 17 to 22 percent lighter — excluded, never
  aliased onto an IPE row), the joist (J) series no stockist source lists, and the HEA/HEB,
  UPE and UPN series of the same standard, which the environment does not carry.

## Checks

The loader-level tests pin the whole set: every entry admitted, `i_shape`, the declared
standard string, no declared-area warning, the mass-versus-area bound, the complete
designation list in the loader's order, spot values for one row of each family group, and the
`NOT_FOUND` refusals (unstocked EN rows, UBP, PFC, IPEAA, spelling variants). The end-to-end
test creates members on a stocked UB and UC with the catalogue areas and exact masses,
pins the copied libraries in the project, and refuses the same out-of-list designations
through the real binary. The environment keeps its version, its libraries list gains the
second file, and nothing of the existing IPE or SANS 50025 rows changes.
