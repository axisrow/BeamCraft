# D04 extension: assembly (multi-element) drawing views

Scope: fork issue #825 (D-family, after K8). Baseline: verified fork `master`
`f056f120` (2026-12-12). Extends `d04-drawing-views.md` and `d05-drawing-sheets.md`:
every view of a document today resolves exactly one subject, `DrawingSpec.member`
("the sole selected straight member"). Frame, canopy and joint (узел) sheets need a
view that shows several members together, each with its position mark. The design was
specified as a draft, acked by the owner unchanged, and the deferred items (section
callout trace on a parent view, plates/bolts/welds as subjects, an assembly-reference
subject, auto-fit scale) stay open in the issue. Plates as subjects landed afterwards
(fork issue #946, "What is drawn per member" below); bolts, welds and the rest stay open.

## Subject model: an explicit element set

`DrawingSpec` gains `subjects: Vec<ElementId>` — additional elements drawn by every
view of the document beside the primary member. The full view subject is
`{member} ∪ subjects`. Not an assembly reference, for three reasons:

1. **Joints are ad-hoc selections.** A узел drawing shows two-three members plus
   connection material that may span two assemblies (or none). An assembly reference
   can only show one assembly's parts; the drafter would have to model an assembly
   per drawing, which is modelling overhead, not drawing intent.
2. **No new model dependency at admission or resolution.** An assembly reference must
   walk `bim:partOf` at resolution time (A01 graph), decide nesting depth (A16 is
   still open), and answer what an assembly with zero parts shows. The element set
   needs none of that: typed UUIDv7s, bounded count, distinct.
3. **The reference can layer on top later without a contract change.** Resolving an
   assembly reference *into* a set (sugar over the A01 membership walk) reuses this
   same projection core; the reverse is not expressible.

Relation to levels and saved views: the subject set is document drawing intent, like
`member`. Saved views (W01) and levels carry display state; the assembly view never
reads either — a drawing shows its own fixed basis of its own pinned source, and
freshness stays the document-level pin comparison (a model change marks every view
stale together; an explicit refresh re-binds).

Bounds and identity: `MAX_SUBJECTS = 16` (parity with `MAX_VIEWS`), so one view draws
at most 17 member bodies. Subjects are pairwise distinct and distinct from `member`
(`INVALID_ARGUMENT`); the count over the cap refuses `LIMIT_EXCEEDED`. They are model
element identities and do **not** join the document/paper identity space, exactly as
`member` does not. Admission grants no claim the elements exist or what kind they have:
an absent subject, or one that is neither a member nor a plate, resolves to the explicit
unresolved state, named with its element — never silently dropped.

## What is drawn per member

Exactly the existing per-member wireframe contract, per subject: the canonical twelve
named box edges in frozen role order, or the evaluated face-boundary wireframe of a
reshaped body (cut/fitted member), each edge keeping its semantic `FeatureId`;
`BOUNDARY_WIREFRAME_BUDGET` (64) stays per body. Members and plates: a plate draws by the
same two rules under its own identity and its own feature addresses (fork issue #946 — a
joint's end plate is a subject, never the primary member, whose dimension binds member
vertices). Measured on a 300 × 200 × 12 plate: twelve named edges without holes; one
sixteen-point hole is 56 boundary edges and takes the boundary path; two are 108 named
edges and keep the named-edge wireframe, so the outline and the holes always draw. A
subject of any other kind is `unsupported_body` — bolt and weld representation is its own
future contract change.

## Unresolved semantics: one unresolved member refuses the view

A multi-element view with one unresolvable member would either draw a partial frame
scheme or silently drop a part. Neither is honest, so:

- `projection::MemberBody { element, edges }`, `AssemblyUnresolved { element, reason }`
  and `MembersProjection` (one body per member, or the first failing member named)
  carry the per-member breakdown; `MemberSection`/`MembersSectionProjection` add the
  member's own cut contour; `MembersDetailGeometry`/`MembersDetailProjection` carry
  the mapped per-member edges plus the detail's own mapped region ring.
- New resolution entries beside the frozen ones: `resolve_members` (primary or placed
  view), `resolve_members_section`, `resolve_members_detail`. The existing
  `resolve_view`/`resolve_section`/`resolve_detail` keep their exact single-member
  contracts, and the derived drawing layer keeps the D02 contract explicitly:
  `projection::resolve_primary` (one member, one dimension) feeds `derived::encode`, so
  the layer stays primary-member-only and sized within `MAX_DERIVED_BYTES` for every
  admitted document — a member count never grows its bytes, and the document store's
  reader budgets stay untouched. The complete assembly picture is the sheet export; the
  derived layer is the D02 associative preview of the primary member, and its descriptor
  pins that scoping (`view=primary-member`).
- `projection::resolve` keeps its shape: the body becomes the union of the members'
  edges when `subjects` is non-empty (empty subjects resolve edge-for-edge as before,
  regression-tested); the dimension still binds `spec.member`'s anchors. When any
  member is unresolved the dimension is unresolved with the same reason — no partial
  assembly is ever reported resolved.
- Export refuses an unresolved members projection (`InvalidArgument`, "unresolved
  drawing geometry cannot be exported"), primary and placed alike.

## Member position marks

Marks come from approved numbering (A09): the `steel:numbering:series` /
`steel:numbering:number` prim properties of the retained source archive, read with
`Mark::text(GroupKind::Part)` semantics. Source policy: **resolved at export time
from the pinned source, never cached in the document** — D01 rule 3 holds for marks
too; refresh the pin and marks re-resolve with everything else. The read opens the
archived assets the same verified way the BOM/IFC readers do.

- An element with no stored mark draws no mark — numbering is optional workflow;
  nothing is fabricated (the dimension contract's no-fabricated-mark rule applied to
  marks). A member with an empty projection (a detail clipped to nothing) carries no
  mark either: no fabricated position.
- A mark whose text the stroke glyphs cannot draw refuses the drawn export, typed —
  the same every-mark-draws rule that refuses an undrawable title block field
  (visual audit finding 11).
- Marks draw on the sheet surface only (SVG and PDF): each view renders one
  `membermark` layer keyed `data-view`, on top of its own strokes. The loose-paper
  export and the print pipeline stay geometry-only.

Placement and collision policy (in `drawing::sheet`, where annotation placement
lives): each member's mark anchors at its projected bounding box's top-left corner,
one gap outside the geometry, and steps up one text line at a time while its text box
would strike through strokes already on the sheet or sit on an already placed mark,
within the bounded search the detail callouts use; beyond it the nearest line clear
of the other marks wins. The search is the detail callouts' own logic, extracted into
`clear_text_origin` and shared; names never overwrite each other. No leader line: a
leader is annotation the drafter adds as a drawn object; a fabricated leader would
fight the hand-placed objects.

## Scale over collective bounds

Scale stays authored per view — nothing is placed or scaled automatically. N members
multiply the paper extent of one view; the existing guards generalize for free: the
per-member `MAX_PAPER_MM` projection bound, the frame fit refusal and the title-block
interior refusal all run on the union geometry. A collective outline that outruns the
sheet refuses; it is never rescaled or clipped.

## Integration with D05

`drawing::sheet::layout` takes the members projections (primary, placed, sections,
details) and the resolved mark table beside the primary projection (still needed for
the dimension groups). Every existing check — annotation below the lowest stroke,
dimension groups of the primary view, callout clearing against all drawn strokes,
frame/title-block refusals — runs on the union geometry unchanged; detail callouts
clear the member marks too (marks place first, callouts step against everything).
The sheet metadata line gains ` subjects={n}` only when the document has subjects;
single-member documents keep their exact metadata line, and with an empty mark table
their sheet output is byte-identical to before (regression-tested).

## Wire format and CLI

The intent root gains one optional property, `drawing:subjects string[]` (canonical
UUIDv7s, caller order) — subjects are intent properties like `drawing:member`, not
prims, so `MAX_INTENT_PAGE_ITEMS` (64) is unchanged. The schema descriptor
`beamcraft-drawing-usd/4` gains `subjects=drawing:subjects;subjects-cap=16` in place
(the D04-slice-2/D05 pattern: descriptor string extended, version token kept). The
price is the same as every earlier extension: document stores written by the earlier
descriptor refuse at the new decode. An empty subject authors no attribute, so a
single-member document's canonical intent bytes are exactly the frozen ones; the
canonical re-encode comparison keeps every other deviation out.

CLI parity (slice 2): `create-drawing`/`refresh-drawing` gain repeatable
`--subject UUID` (document intent, authored at create, re-specified on refresh — the
same parity as `--id` and the anchors); `edit-views` is unchanged, the subject is not
a paper object, and changing subjects means a fresh `create-drawing`, exactly like
changing the member. `inspect-drawing` reports `subjects`; the marks read opens the
retained source archive, no live store on the command line. Typed refusals: unknown
subject UUID → `INVALID_ID` at CLI parse; absent subject → `missing_owner` named with
its element; subject that is neither a member nor a plate → `unsupported_body`; unresolved
members on a drawn
export → `InvalidArgument`; `--subject` repeated or equal to the member → admission
refusal.

## Boundary

Deferred with the owner's ack, tracked in issue #825: section callout trace on a
parent view (sections have no parent in the contract; the trace across several
members' outlines with arrows is its own contract addition and the natural next
D-task per the КМД sample), plates/bolts/welds as subjects, an assembly-reference
subject over A01 membership, auto-fit scale (never).
