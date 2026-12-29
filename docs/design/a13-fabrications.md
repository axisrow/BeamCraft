# A13 first slice: fits, cuts, chamfers, split and combine

Date: 2026-10-28. Status: **experimental first slice; A13 acceptance is NOT claimed.**
Branch `feat/a13-cuts-chamfers-split`. The member polygon cut of epic #556 slice 1 joined
2026-11-20 on `feat/a13-member-prism-cuts`; the member part cuts and the oblique part cuts
of epic #556 slice 2 landed on top, slice 5 (pick/snap on cut edges) closed the epic's
interactive half the same day (see the epic-556 sections below).

The seven fabrication operations of the A13 card, on the plate and straight-member forms
already on `master`, as A-2 operation records: line, polygon and part cuts, fitting an end to
another part, chamfers, splitting a part in two and combining two parts. Everything reuses the
two certified kernel operations; the commands derive their records at admission and the
ordinary replay rebuilds each body.

## What is implemented

```text
beamcraft cut-by-line     --id --operation-id --point-a --point-b --axis --keep
beamcraft fit-end-to-line --id --operation-id --point-a --point-b --axis
beamcraft cut-by-polygon  --id --operation-id --polygon "X,Y;..."
beamcraft cut-by-part     --id --operation-id --tool
beamcraft fit-end-to-part --id --operation-id --tool
beamcraft chamfer-part    --id --operation-id --vertex-index --first-distance --second-distance
beamcraft chamfer-edge    --id --operation-id --from --to --distance-x [--distance-y] [--face]
                          [--shape straight|round|hollow|square]
                          [--from-end|--to-end full|straight|bevelled]
                          [--from-end-length|--to-end-length MM]
beamcraft update-chamfer  (the same options; --operation-id names the chamfer)
beamcraft split-part      --id --new-id --new-name --operation-id --point --normal --keep
beamcraft combine-parts   --survivor --consumed --operation-id
  model::CutByLine | FitEndToLine | CutByPolygon | CutByPart | FitEndToPart | ChamferPart
       | SplitPart | CombineParts
    --> engine fabricate.rs: the derived record or state change, admitted like CutByPlane
    --> one revision, one undo unit; mesh, volume and mass rebuilt in the same transaction
```

| Operation | Stored record | Replay |
|---|---|---|
| line cut | `plane_cut` (A03 form) | kernel `plane_cut` of the plane through the line and the axis |
| polygon cut (plate) | through-cut record, kind `polygon_cut` | kernel `through_hole` prism subtraction |
| polygon cut (member) | owned `MemberHoleRecord`, kind `polygon_cut`, a through cut | kernel member prism subtraction (`member_through_hole`, the G14 cutters) |
| part cut (plate) | through-cut record, kind `part_cut`, with the mapped prism axis | kernel `through_hole` (vertical) or the oblique through-cut |
| part cut (member) | member record, kind `part_cut`, the tool mapped into the member frame | kernel `member_through_hole`, the general-direction cutter |
| fit | `plane_cut` from the tool face nearest the target's extent midpoint | kernel `plane_cut` |
| line fit | `plane_cut` through the line and the axis, kept on the extent midpoint's side | kernel `plane_cut` |
| chamfer | `plane_cut` through two edge distances at a contour vertex | kernel `plane_cut` |
| edge chamfer | a cut record with an edge part | kernel `convex_subtract` of the closed profile |
| split | a `plane_cut` record on each half; the second element is created in the transaction | `plane_cut` twice |
| combine | the survivor's extended axis; the consumed member is deleted | member re-evaluation |

Polygon cuts share the A04 hole record form with an explicit `steel:hole:kinds` token
(`hole` / `polygon_cut` / `part_cut`), one shared per-element ordinal counter and the same
`cut:f.h<ordinal>` wall ids, so a cut never numbers as a fastener hole. Instance prims mirror
the kind token with the other shared shape properties. The member cuts mirror the same kind on
the member's own record list: `MemberHoleRecord` grows the `kind` field, stored as the eleventh
record attribute `steel:mhole:kinds` (`hole` / `polygon_cut` / `part_cut`; the descriptor's ten
became eleven, pre-alpha stores are not migrated, the standing rule), and joins the member's
per-member counter and `cut:f.h<ordinal>` wall ids. A combine refuses a parallel axis offset
across the survivor's line.

## Edge cuts

`chamfer-edge` takes the edge of a plate, beam or column off between two points on it. The points
lie within 0.5 mm of one straight outer edge, in the coordinates of the part. The two distances
reach from the edge along its two faces. The first face is the one that looks most along the part's
Z, then Y, then X, or the one `--face` names by its outward normal. The faces need not be square to
each other.

| Shape | What goes |
|---|---|
| `straight` | the corner under a flat bevel |
| `round` | the corner outside an arc, so the edge is rounded |
| `hollow` | a cove around the edge |
| `square` | a rebate |

Each end is `full` (on to the end of the edge, whatever the point), `straight` (square at the point)
or `bevelled` (runs out to nothing at the point over a length).

The record is an ordinary cut record in the same list and ordinal counter as plane cuts, with the
fields of an edge cut beside it (`steel:cut:edge*`, `steel:cut:profile*`): the shape, the end point,
the second direction, the profile of the new surface as distances along the two faces, and the ends.
The groove a weld needs is the same record with the shape `groove` and the weld in
`steel:cut:generatedBy` ([A15](a15-weld-geometry.md)). `remove-cut` removes a chamfer, and only the
weld changes or removes a groove.

On replay `steel::engine::edge_cut` closes the profile 0.1 mm outside both faces and subtracts it as
overlapping convex prisms. Only the profile then touches the part, never a side of the cutter. The
new faces are `cut:f.e<ordinal>...`. A flat face a cut has touched is triangulated again from its
outline, so repeated cuts leave no slivers.

In the window the **Chamfer edge** tool takes a part, then two points on an edge, and makes the
chamfer at once; a part selected before is taken as it is. The shape, the distances and the ends are
in the panel. A click on the mark of a chamfer shows the same fields with its values and Remove. The
mark of a groove names its weld and selects it.

Limits: one straight edge at a time, no chain of edges and no arcs; the edge moves neither with the
contour nor with the length of the part.

## The member polygon cut (axisrow/BeamCraft#556 slice 1)

`cut-by-polygon` grows the member form: `--axis-point "U,V,W" --axis-direction "X,Y,Z"` plus
the polygon, in the A04.2 member-hole frame (the origin is the first axis point, `u` along
`X_r`, `v` along `Y_r`, `w` along the axis `Z_m`; the polygon lives in the hole-frame XY, `x`
along `+Z_m`, `y` along the direction crossed with `+Z_m`, relative to the axis point). The
cut is a through cut only; the direction must stay in the member's section plane (no axial
component — the kernel cutter is perpendicular to the axis). The command derives one owned
`MemberHoleRecord` of kind `polygon_cut` (authoritative polygon, extent `through`, no owner)
at admission — the shared project-wide record identity, the member's 64-record cap, the
member's persistent ordinal counter — and the ordinary member replay subtracts the prism with
the certified G14 operation. The frame fields must be present exactly when the target is a
member; a mismatch is an argument error, not a geometry one. `update-hole`/`remove-hole`
refuse a polygon-cut record with `INVALID_ARGUMENT`, exactly as the plate records do.

Replay ceilings (each inherited from the member-hole stack the cut rides on, all typed
refusals that change nothing): a member whose element frame is not the coordinate axes (a
roll, a skew), a curved member or polybeam; a footprint that crosses a wall outline, touches
a hard edge or another record. Composition of several records on one member works when the
records run along the member's `Y_r` (the kernel's Z, whose band walls the X-extrusion
contract admits); a record along `X_r` (the kernel's Y) leaves band walls that are neither
axis-parallel nor kernel-Z-parallel, so the next record on that member refuses with
`BodyNotPrism` (the standing G14.2 limitation — `steel::engine::member_hole` regression-tests
the rule). Hollow sections with sharp corners (a zero radius) and solid sections are served;
a hot-rolled hollow section whose walls mix axis-aligned flats with fillet arcs refuses with
the standing wall-mix refusal (`BodyWallUnsupported`, lifting unassigned). After a cut on a
faceted wall (a CHS) the member keeps one record for the same reason. The removed volume is
the certified exact value of the replay: the parallel-wall identity `A * t / |n . d|` on flat
walls, the clip pieces' moment enclosure on faceted ones.

Inventory of the first sub-task's fits-and-chamfers row: `fit-end-to-part` and `cut-by-line`
already serve member targets (derived `plane_cut` records, replayed); `chamfer-part` refuses a
member target with `UNSUPPORTED_GEOMETRY` — its admission is plate-shaped (a contour vertex
plus two distances in the contour plane), and a member-end chamfer is a plane-cut pair at an
end or a profile-level corner treatment, still unassigned.

## Epic #556 slice 2: member part cuts and oblique part cuts

`cut-by-part` accepts a member target: the tool plate's contour and prism axis are derived
once at admission into the member frame (the hole frame's x is the member axis projected
onto the plane perpendicular to the cut direction, y completes the right-handed frame, which
reduces to the A04.2 convention for a section-plane direction) and stored as an owned member
record of kind `part_cut` under the shared per-member counter and `cut:f.h<ordinal>` wall
ids. The kernel's certified prism cutter generalizes to a direction with an axial component:
a slot may lean along the member (a knife plate at the brace angle) while the certified
perpendicular results stay bit-exact. A purely axial direction — a prism that would enter
through the end caps instead of the walls — is refused `UNSUPPORTED_GEOMETRY`, as is a tool
whose transverse part vanishes.

The plate part cut drops the parallel-to-target restriction: any relative rotation is
derived, the tool contour is projected along the prism axis onto the target's `z = 0` plane
(the projection is what both cap openings translate through) and the mapped band must reach
past both faces at the outline's extreme axis heights. The prism axis is stored on the
record (`steel:hole:axisDirections`, unit, positive Z part) and the replay sweeps the mapped
outline along it; a prism lying in the target plane never crosses a face and is refused.

Limits (the slice's honest boundaries):

* One oblique member cut per member: a body cut obliquely no longer satisfies the kernel's
  X-extrusion contract, so a later member hole (round, polygon or part) on it refuses the
  evaluation and the member keeps its last valid state. Order the cuts: perpendicular holes
  first, the leaning slot last.
* A member part cut is a through cut only; the purely axial and the blind forms stay
  refused.
* A plate part cut is a through cut too: the mapped prism must pass both faces, and a
  subsequent hole on the obliquely cut plate refuses the same way (the body stops being a
  Z-prism for the cap machinery).

## A beam or column as the tool (Apibim-com/BeamCraft#851)

`cut-by-part` and `fit-end-to-part` take any part as the tool, not only a plate. A straight
beam or column (`steel::engine::fabricate::MemberTool`) is built the way its own body is:
the section outline around the shifted section origin on the solid's start face, extruded
along `Z_m` over the solid length (the P14 offsets included).

* **Cut by part.** A member target takes a member `part_cut` record along the tool axis
  with a **ranged** extent `0 .. length`, so the cut stops where the tool stops; a range that
  ends inside material is the kernel's blind-cut refusal. A plate target takes a plate
  `part_cut` record whose every prism line must carry tool material past both plate faces.
  A tool running along a member target's axis is refused, as for a plate tool.
* **Fit.** The target is trimmed at the side face of the tool's section box that faces the
  target's extent midpoint (a beam end against a column flange); a midpoint inside the box
  names no face and is refused.
* **Limits.** The tool cuts with its outer outline: a tube's or box's cavity is not left in
  the target. A curved member or polybeam is not a tool. Moving the tool afterwards never
  updates the cut, as for a plate tool.

## Epic axisrow/BeamCraft#556 slice 5: pick/snap on cut edges (the last slice)

The cut-generated edges and vertices of member bodies are addressable: the seams of polygon
cuts, the walls of oblique part cuts and the rims of member holes resolve through the same
`LookupFeature`, `ListFeatures`, `Pick` and `Snap` surfaces the box world uses, with ids that
follow the cutters' own `cut:f.h` vocabulary. The
[cut-edge features amendment draft](../contracts/f06-cut-edge-features-amendment-draft-v0.1.md)
holds the grammar: rim vertices `cut:v.h<n>[.w<k>].<axis>.<j>`, rim edges
`cut:e.h<n>[.w<k>].s<j>.<axis>` and corner edges `cut:e.h<n>[.w<k>].v<j>` on axis-aligned
body faces (the flat-wall served set: solid rectangle members and plates). Snap resolves a
cut edge's nearest point and midpoint exactly like a plate cut edge. The Limits:

* Rims and corners on faceted or contour walls (hollow sections, CHS), cap edges, and the
  round plate hole's one-wall rim stay unnamed — the walls themselves keep their names, and
  a well-formed id over an unnamed feature is `GEO_FEATURE_NOT_FOUND`, explicitly.
* Record kinds that add no prism walls (plane cuts, fits, chamfers) name no cut edges; their
  cap corners keep the cap-corner amendment's names.

## Working with cuts in the window (Apibim-com/BeamCraft#851)

* **Coordinates.** The window picks in world millimetres; the worker turns a picked plane or
  line into the part's own frame with the part's placement before it calls the command, so a
  part that is moved or rotated is cut where the user picked. `cut-by-plane`, `split-part`
  and the new line cut take world input from the window; the CLI still takes part-local
  values.
* **Line cut.** Pick the part, two points of the line, then a point on the side to remove.
  The plane holds the line and the sight direction of the second pick; the side is the sign
  of the third pick against that plane. A pick on the plane itself is refused.
* **Choosing what a click selects.** Tab over a resting pointer steps through everything
  under it, nearest first: the cut or hole whose face the ray hits, its part, then the parts
  behind (`views::pick_candidates`). A click selects the one offered; moving the pointer
  more than 3 points starts again from the nearest. Off a placement only: while a point is
  being placed Tab still steps through the snaps.
* **Marks.** Each cut, fitting, chamfer and hole carries a small mark at the centre of the
  first face it made (`views::record_marks`); a click on a mark selects that record. "Cut
  marks" on the View tab hides the marks and keeps records out of the Tab list. It is a
  display setting of the window and never changes the model.
* **Editing.** The part reading lists its records (`part_view::Fabrication`: identity,
  family, ordinal and, for a plane record, its part-local plane). A selected plane record is
  changed or removed with `update-cut` / `remove-cut`, a through record removed with
  `remove-hole`, each one revision and one undo step.
* **Faces name their record.** `cut:f.p<n>` is plane record `n`, `cut:f.h<n>...` through
  record `n`; the window maps a hit face to a record by that ordinal, never by a mesh index.

## Fit by line, one tool per button and many parts at once

* **`fit-end-to-line`.** The plane through two points and an axis (the sight direction when
  picked in a view), as for `cut-by-line`, but no side is given: the side holding the part's
  extent midpoint is kept, the reference `fit-end-to-part` keeps. A line through the middle names
  no end and is `INVALID_ARGUMENT`. The stored record is an ordinary `plane_cut`, so it is
  selected, edited and removed like every other plane record. The fingerprint of `cut-by-line`
  now includes the kept side (`CutByLine/v2`): the same line keeping the other side is a
  different request, not a replay.
* **Ribbon.** The Detailing group of the Edit tab has one button per operation (Fit by line, Fit to part, Cut by
  line, Cut by part, Cut by plane, Split, Combine) instead of a mode list in the panel; the
  single Hole tool sits on the Steel tab beside Bolt holes;
  the command search lists them too.
* **Picking parts.** The line tools act on several parts. Parts selected before the button
  (a box selection included) are taken and the clicks go straight to the line; otherwise a
  click toggles the part under the pointer, a box adds what it takes (Shift takes out), and a
  middle click, Enter or "Pick the line" goes on to the two points. The picked parts are
  outlined on every Fit, Cut and Hole tool, as on the Bolt bench.
* **Cut by plane and Split pick their plane.** Both pick their parts as the line tools do.
  Cut by plane then shows the plane of the part face under the pointer as a shaded square; a
  click takes it, and the next click removes the side it lies on. The taken plane fills the
  typed point and normal, which can be edited and applied with Keep side instead. Split takes
  two points and splits each part at the plane through the line and the sight direction,
  keeping both halves, the new one under the typed name. A typed default normal no longer
  decides the plane: `0,0,1` runs along a beam, which the kernel refuses as separate pieces.
* **A split member ends at the split.** A straight beam or column split by a plane that
  crosses its axis between its ends gets two axes that meet at the split point, so each half
  has its own start and end. A square split adds no record: the plane cuts, holes and end
  offsets go to the half on their side (a plane cut by where it meets the axis, a hole by its
  axis point), and the half that starts at the split has its holes moved back along the axis.
  An oblique split keeps the split record on both halves and stretches each solid to the old
  far end through its end offset, so each body is exactly the old half. A polybeam, a curved
  or grid-bound member, or a plane that misses the axis keeps the old form: two full-length
  copies, each cut.
* **Step hints live in the status bar.** The panels show the picks and the settings; what the
  tool waits for next is told in the bottom-left corner of the window. This holds for every tool,
  the new view and Move and Copy included: no panel shows a prompt, a count of picks or a button
  that restarts them. Esc leaves the tool and Backspace takes a view point back. A tool acts as soon as
  its last pick is in: a hole on the clicked part, a weld on its second part, a bolt group on
  its second point and a drawn grid line on its end point, as the fit, cut and split tools do.
* **One record per part.** The line is applied to each picked part separately, each as its own
  `plane_cut` record in that part's own frame, so the records lie in one plane but each can be
  edited or removed alone. Each part is one revision and one undo step; a part the plane does
  not cut is named in the status line and the others keep their records.
* **Refusals say why.** A plane cut the kernel refuses now names the reason: the plane only
  touches the element, lies on one of its faces, crosses it in separate pieces, or runs
  through an edge; any other section refusal stays "not supported".
* **Holes before cuts on a member.** A member replays its hole records (bolt holes, slots, part
  cuts) over the straight prism first and its `plane_cut` records over the holed body after
  them, as the plates and A03 do. The kernel's member-hole operation serves only a straight
  prism with square end caps, so an oblique fit on a column with bolt holes used to refuse
  ("the body is not a straight prism") when the holes came second.
* **Snapping on cut parts.** A plane cut leaves crease edges no FeatureId names: the cap's own
  edges and a wall edge running from a cap corner to the far end. Snap now offers them, and
  their unnamed ends, as body geometry with no `feature_id`; split pieces of one straight
  edge are joined first, so the midpoint is the whole edge's. Before, a cut part offered only
  its named cap corners and its axis, so the line tools found nothing on a fitted column.
* **Known limit.** A nearly horizontal plane slicing an I-section obliquely along its length
  (both tilts small, for example the normal `0.3, 0.2, 0.93`) is refused by the kernel's seal
  as overlapping result triangles; the cut is refused, nothing changes.

## Cuts that cross the outline or end in material, plate combine, Tekla-style tools

* **Convex subtraction (kernel).** `beamcraft_kernel::ops::convex_subtract` removes a convex
  cutter, the intersection of closed half-spaces, from any certified single-shell body. Every
  triangle is split by every cutter plane with the plane cut's exact side predicate and
  correctly rounded crossing points, shared along each edge, so the split surface has no
  T-junction. Pieces inside every half-space are dropped. On each cutter plane the kept
  section edges inside the cutter face are chained and closed along the face outline, whose
  corners are three-plane points computed once per triple. The loops are grouped into outer
  loops with their holes, so a cap may have several pieces (both flanges of an I), and
  triangulated by G05. A body face lying in a cutter plane counts as if the cutter were moved
  off it by an infinitesimal amount: outward when the two faces look the same way, so a cut
  flush with the surface removes it; inward when they look at each other, so a cutter that
  only touches removes nothing. The seal certifies the result like every other operation. A
  result in two pieces, a cutter that misses, or one that removes everything is refused.
  Caps are named `cut:f.g<ordinal>.<piece>-<plane>`.
* **Replay falls back to it.** When the certified through-hole operation refuses a polygon
  or part cut, the record replays as convex subtractions of its prism. The footprint is
  split into convex pieces: ear clipping, then neighbours merged while the union stays
  convex. The refused cases are a cut crossing the plate outline (a notch at an edge or a
  corner), a member cut that ends inside material or reaches the member end (a beam cut by
  the column it runs into), and any cut after an oblique one. A plain hole that crosses the
  outline still refuses, as F04 says, unless an earlier cut already took the general path.
  A record that the certified operation serves replays byte for byte as before.
* **Combine two plates.** `combine-parts` takes two plates as well as two members. They need
  the same thickness, thickness side and material, one plane facing the same way, and
  outlines that overlap or share an edge. The survivor's contour becomes the union outline:
  edges are split where the outlines meet; pieces outside the other outline are kept; a shared
  piece is kept once when both run the same way and dropped when they run opposite ways. A
  union of several pieces, with a hole, or touching at a point only is refused. The consumed
  plate may carry no holes, cuts, corner treatments or bends; neither plate may be bent or
  carry corner treatments, since those name vertices by position.
* **Cut by polygon (window).** The parts first, as for the line tools, then the corners of
  the polygon. Clicking the first corner again, a middle click or Enter closes the polygon and
  cuts. The worker maps the points into each part. For a plate they are projected along the
  sight direction onto the plate plane. For a member they become the member form of
  `cut-by-polygon`, whose axis is the sight direction in the section plane. A view along the
  plate or along the member is refused.
* **Moving a plane cut.** A selected plane record shows an arrow along its normal at its mark.
  Dragging the arrow moves the cut in whole millimetres, or tenths with Shift. The release
  saves one `update-cut`.
* **Chamfer end.** A click on a side face near a beam or column end chamfers the corner at
  the edge where that face meets the end. The two legs are along the part and into the end.
  The part's axis is the longest spread of its mesh vertices, and the end is its extreme
  vertex along that axis. The result is an ordinary `cut-by-plane`; the CLI makes the same cut
  with that plane.
* **A many-part batch is one undo step.** A line, plane or polygon tool applied to several
  parts makes one revision per part. Undo and redo step over all of them together while
  nothing else reloaded the model since; otherwise one revision per step, as before.

## Decisions (owner review needed)

1. **Derived records.** The line cut, fit and chamfer parameters are resolved once at
   admission; the stored record is the derived plane, so the stored model does not keep the
   line, the tool reference or the vertex distances. Moving the tool afterwards never updates
   the cut. A kind tag on the record (as for polygon cuts) would restore the provenance when
   UI authoring needs it.
2. **Through-cuts first.** Polygon and part cuts replay with the certified through-hole
   operations when they can. A cut those refuse replays as convex subtractions of its
   prism: crossing the outline, ending in material, or following an oblique cut. A plain
   hole crossing the outline is still refused.
3. **Split and combine are state changes, not geometry records.** A split creates the second
   element in the same transaction and appends the matching `plane_cut` record to each half;
   a combine extends the survivor's axis and deletes the consumed member, with the revision
   ledger carrying the operation. Both refuse instance-shared elements.
4. **Combine restrictions.** Members: same pinned profile, orientation, roll, section
   placement and material, collinear touching or overlapping straight axes on one line; a
   consumed member with cut records is refused (they would be lost). Plates: the rules in the
   section above.

## Not done (not claimed)

* Member-tool fits, polygon cuts on polybeams, A12 arc-contour acceptance rows.
* Changing a through record from the window; plate corner chamfers from the window. The cut
  geometry itself is always drawn; the marks are what the view setting hides.
* A cutter that leaves the body in two pieces (a cut right
  through a beam is a split, not a cut).
* A plate combine that keeps the consumed plate's holes or cuts, or a combine of plates
  facing opposite ways.
