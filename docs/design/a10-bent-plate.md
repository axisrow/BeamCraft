# A10: bent plate — folds and rolls as owned operation records

Date: 2026-10-31. Status: design note for the A10 bent plate (`beamcraft-model` command
`BendPlate`, `beamcraft-engine` module `bend`, the `bend-plate` CLI command). Task card:
`docs/plan/tasks.md` A10 / M (milestone M1); issue axisrow#190. Depends on G13 (the ruled
loft primitive, merged) and A12 (thickness side and corner treatments, merged). Foundation
for nothing else; A11 (lofted plate) shares the G13 primitive but authors its two face
contours directly.

## 1. The developed blank is the authored contour

A bent plate is authored exactly like any plate — a contour in the element-local plane
`z = 0`, a thickness — plus bend operation records that say how the mid-surface leaves the
plane. The contour of a bent plate is its **developed mid-surface outline** (the unfold):

* bending about the mid-surface preserves the development, so the unfolded outline is the
  authored contour and is reported unchanged (`outline_mm`, `contour_points_mm`);
* one bend's annular-sector cross-section area is `|angle| x t x (r + t/2)` — exactly the
  thickness times the developed length the bend consumes — so the analytic volume of any
  bent or rolled plate stays `outline area x thickness`. The radii only redistribute the
  material; the sealed mesh sits inside that value within the reported facet deviation.

## 2. Records

`BendRecord { operation_id, spec }` on the plate, appended by `BendPlate` (the A-2 record
vocabulary of cuts and holes). At most `MAX_BENDS = 16` records; a roll requires the plate
to carry no other bend. The record is removed by undoing its command; there is no removal
command in this slice. Every instance of a shared definition takes the same records, as a
cut does. A committed record is re-admitted at every evaluation.

* `Fold`: the line `a - b` in the blank plane, the inner radius `r`, the signed angle
  `a` in `(-pi, pi) \ {0}`. All folds of one plate are parallel to one side pair of a
  **rectangular** blank. A fold consumes the developed length `|a| x (r + t/2)` about its
  line; the bend regions must fit the blank and must not overlap.
* `Roll`: the axis `a - b` in the blank plane. A cylinder (`radius_b` absent) wraps a
  rectangular blank across its cross extent: the wrap angle follows from the development,
  `theta = L / (r + t/2)`, and stays below a full turn (the sealed body is a genus-0 shell).
  A cone (`radius_b` present) rolls a blank that is the **developed annular sector about
  `a`**: every boundary point sits on one of two arcs about the apex; the two authored mid
  radii must share one apex ratio with the sector's radial range
  (`r_a / s_in == r_b / s_out = sin(phi)`), the axial span must satisfy
  `|b - a|^2 = (s_out - s_in)^2 - (r_b - r_a)^2`, and the developed angular extent — the
  complement of the largest gap about the apex — gives the true wrap angle
  `theta = theta_dev / sin(phi)`.

Both forms refuse corner treatments, cuts and a thickness side: the unfold is the
mid-surface, so nothing of the flat-plate evaluation applies. Holes are served on the flat
runs of a fold (section 6).

## 3. The body

One G13 ruled loft of the derived cross-section and its translation along the fold-line or
roll-axis direction (`ruled::loft`); the seal's analytic prism self-check applies to the
exact translations (folds and cylinder rolls). The cross-section is derived in the engine:

* folds walk the developed mid-line isometrically — flats keep their developed lengths,
  each bend is one true arc of the mid radius `r + t/2` — and the closed counter-clockwise
  section offsets both sides by `t/2` (the centre-side arc keeps `r`, the far side `r + t`);
* rolls build the annular-sector section directly from the recognized radii.

Bend arcs are faceted to at most the 0.05 mm chord deviation (the round-hole rule of F06
A-2 D-2) and the kept deviation is reported as `arc_deviation_mm`. A cross-section whose
offsets pinch (strong opposing folds) is refused by the kernel's contour admission as
`INVALID_ARGUMENT`; a wrap of a full turn is refused before the loft. The quantity record
uses the `kernel-a10-bent-plate-volume/1` label; `width_mm` / `length_mm` are the body's
element-local bounding-box extents. Numbering is unchanged: the hashed local surface
triangles distinguish two bent plates with the same blank.

## 4. Storage

Seven parallel attributes, all or none, as for the corner arrays:
`steel:plate:bendOperationId` (uuid7), `bendKind` (`fold|roll`), `bendLineAMm`,
`bendLineBMm` (`double3[]`), `bendRadiusMm`, `bendRadiusBMm` (`double[]`), `bendAngleRad`
(`double[]`). A fold stores its radius twice and its angle; a roll stores a zero angle and,
for a cylinder, its one radius twice. The `Bends` change replaces the record list as a
whole; the bend attributes are shared-definition properties (P11) and are cleared by the
mesh invalidation path. The schema descriptor's digest changes with the slice, as it does
in every slice; pre-alpha stores are deliberately not migrated.

## 5. Acceptance

The kernel fixtures (`crates/kernel/tests/a10_bent_plate.rs`) compare the sealed quantities
with independent closed forms: the right-angle fold and the two-fold channel against
`t x developed area x width` and the perimeter form, the cylinder roll against the
annular-sector prism, and the cone roll against both the band closed form and the
development alone (machine precision between them). The engine tests replay the same
invariance through `evaluate_plate`, including the two-radii-one-volume check, and the
documented refusals. The CLI end-to-end tests run `bend-plate` against the real binary:
the recorded volume, the replay, the overlapping-fold refusal, the undo, and the copy.

## 6. Holes of the developed blank (upstream #769, item 6a)

A hole of a bent plate is a hole of the developed blank: cut the flat, then bend. The plate's
ordinary A04 hole records (F04 section 4, amendment A-2) are authored on the blank in
element-local `z = 0` and need no new attribute, so the schema descriptor is unchanged. The
maintainer's direction of 2026-11-22 keeps the scope to a simple directional hole or cut; no
boolean on the curved body, no B-Rep and no general solid modelling is involved.

* **The cut is normal to the flat run.** A record must lie inside one flat run of the fold,
  clear of the bend regions, the blank edges and the other holes; `evaluate_plate` maps it to
  that run and cuts it through the run's two broad faces. A record outside every run, and any
  record on a roll (which has no flat run), is `UNSUPPORTED_GEOMETRY`.
* **The construction is a strip cut that the G09 seal certifies**
  (`steel::kernel::strip_hole`). The folded body is the G13 loft of the cross-section along
  the fold direction, so a flat run is a pair of broad wall faces (`ruled:w<i>`). Both are
  re-triangulated with the hole rings as further holes through the kernel's cap triangulation
  and its exact admission (the through hole of a plate keeps its caps the same way), the rings
  are joined by the hole walls `cut:f.h<ordinal>.s<k>`, and the seal certifies the closed
  shell against the analytic volume (the body minus each ring's exact prism,
  `area x thickness`), its Euler characteristic (minus two per hole) and its genus (plus one
  per hole). A ring is placed on each face by the affine map of that face's own corners, so
  it lies on the face plane whatever the fold direction; the corners are told apart by their
  place on the strip, not by exact ties of rounded projections (on a fold line that is not
  axis-aligned two corners of a face share their `u` only in exact arithmetic), and the cut
  refuses unless each face is the authored strip and every placed ring point projects back to
  its authored place. The kernel's directed member cutter does not serve the folded body: its
  bend facets always lie inside a perpendicular cutter's range, and it refuses the mix of flat
  and faceted walls.
* **Quantities.** The net volume is the certified mesh, the gross volume stays the thickness
  times the developed area, and the removed volume is measured between the meshes, so a hole
  removes exactly its prism whatever the faceting of the bends. A holed bent plate carries the
  label `kernel-a10-bent-plate-hole-volume/1`; an unholed one keeps its label.
* **What stays refused.** Plane cuts, polygon cuts, part cuts and corner treatments on a bent
  plate, and the deprecated create-authored holes. A bolt group that generates holes does not
  drill a folded plate: its decision reads the developed outline's box in the flat, which is
  not where the folded material lies (`UNSUPPORTED_GEOMETRY`, field `hole_mode`). The other
  way round, `bend-plate` refuses a plate while a bolt group owns one of its hole records
  (`DEPENDENCY_CONFLICT`, `DV-REL-009`): the group regenerates its holes on the flat plate it
  listed and could not serve the folded one. A copied part carries its records unowned, as
  before, and folds.
* **Consequences.** `add-hole`, `update-hole` and `remove-hole` address a bent plate's records
  in developed coordinates; `bend-plate` on a drilled plate serves the hand-placed holes that
  fall in flat runs; `copy-element` carries the records with fresh identities, as for any
  plate. One command stays one revision and one undo unit. The feature table is unchanged: a
  ruled-loft body has none, so `list-feature` still answers `GEO_FEATURE_NOT_FOUND` for a bent
  plate, holed or not.

The engine tests (`crates/steel/src/engine/bend.rs`) compare the removed volume with the
closed form of the regular polygon's area times the thickness, place the rims of a hole of the
vertical leg on both of its faces, cut two records of one run together and pin every refusal;
on a blank whose fold line is not axis-aligned every ring vertex of two holes is found at its
authored place on the developed blank. The kernel tests (`strip_hole.rs`) run the cut on a flat
strip directly: two holes in one seal, and a face that is not the authored strip refusing. The
CLI end-to-end tests run `add-hole`, `remove-hole` and bolt groups against the real binary. The
directional pass that selects the portions by a direction and a penetration depth, completing
the directive, is the next slice on this foundation; native UI invocation is a later slice.
