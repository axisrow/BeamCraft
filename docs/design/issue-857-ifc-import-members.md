# Steel IFC import (issue #857)

`import-ifc` turns one received steel IFC4 file into native members of an editable project,
or refuses it as a whole. Slice 1 delivered the member skeleton and slice 2 the export round
trip (both below); the slices plan is pinned in the issue thread (slice 3: plates with holes,
materials and the completed loss list).

## Reading side (`beamcraft-ifc::members`)

A bounded, name-driven reader over the same framing the study scan (`read`) accepts. It
indexes the DATA sections and resolves references like the shapes reader does — the instance
index, the placement chains and the argument splitting live in the shared `placement` module
both readers use.

A member is an `IfcBeam` or `IfcColumn` product whose body representation is `SweptSolid`
over an `IfcExtrudedAreaSolid`. The admitted profiles are the ones a parametric or custom
section can be built from: `IfcIShapeProfileDef`, `IfcRectangleProfileDef`,
`IfcRoundedRectangleProfileDef` (rounding radius zero), `IfcCircleHollowProfileDef`,
`IfcArbitraryClosedProfileDef` and `IfcArbitraryProfileDefWithVoids` over `IfcPolyline`
curves. The designation is the profile's `ProfileName`.

Decisions pinned here:

- **The extrusion runs along the solid position's own +Z.** A skewed `ExtrudedDirection`
  needs a section frame this slice does not build, so the member is refused with a loss
  (`EXTRUSION_NOT_ALONG_Z`), never flattened.
- **A profile-level `Position` must be the identity.** The profile sits at its position
  frame's origin; a shifted or rotated one is refused (`PROFILE_POSITION_UNSUPPORTED`).
- **A tapered flange or a non-zero flange edge radius is refused** (`PROFILE_SLOPE_UNSUPPORTED`,
  `PROFILE_EDGE_RADIUS_UNSUPPORTED`), never approximated by the parallel-flange family.
- **No admitted geometry means no member, and a listed loss with the instance number.** The
  loss list is capped at 64 entries like `ifc-inspect`, with a truncation flag.
- **The member cap is 65,536** (the engine's element budget). A file beyond it sets
  `members_truncated`; the import refuses such bytes whole.
- The import admits only the studied IFC4 subset (`schema_recognized`); the reader is
  name-driven and measures outside it, as the shapes reader does.
- Everything is in millimetres (the declared project unit), Z up, placements composed from
  the product's `IfcLocalPlacement` chain and the solid's `IfcAxis2Placement3D`.

Two entry points read the same candidates and refuse the same members. `members::read`
returns the members and their losses; `members::read_for_import`, the one the import calls,
also accounts for what the editable import omits.

- **A plate is a skipped product** (`PLATE_NOT_IMPORTED`). Every `IfcPlate` counts in
  `product_count` like a beam or a column, whether or not the loss list has room for it; the
  plate and any holes in it are not imported. Plates never change member ordinals.
- **Assemblies and proxies are skipped products.** Each `IfcElementAssembly` and
  `IfcBuildingElementProxy` (E01 §2.2) adds one to `products` and `skipped`, with a loss of
  `ASSEMBLY_NOT_IMPORTED` or `PROXY_NOT_IMPORTED`. The parts of an assembly import
  independently. The `IfcRelAggregates` relationship adds no product.
- **A material assignment is a loss, not a skip** (`MATERIAL_NOT_IMPORTED`). Every
  `IfcRelAssociatesMaterial` is listed; the member it names still imports, without a material
  binding.
- **Holes and cuts on a member are a loss, not a skip**
  (`MEMBER_FABRICATION_NOT_IMPORTED`). The member is listed once, however many it has, and it
  still imports with its uncut section. Two facts trigger the loss: the member hosts an
  `IfcRelVoidsElement` whose opening is an `IfcOpeningElement`, an `IfcOpeningStandardCase`
  or an `IfcVoidingFeature`; or it relates to a `BeamCraft_Element` property set whose
  `VolumeStatus` is current and whose `QuantityAlgorithm` carries the writer's v2 cut marker.
  BeamCraft's own files name holes and cuts this way, without distinguishing the two, and
  write no `IfcRelVoidsElement`. Only a member read as a candidate is listed: a dangling or
  non-opening reference is no loss, and a record whose status is not current is not reported,
  so a stale quantity record stays silent.

## Mapping side (`beamcraft-commands::ifc_import`)

- **Catalogue first.** A designation that answers in the catalogue named on the command
  (`--library`/`--environment`/`--user-library`, the same layered `open_lookup` every other
  command uses) wins: that entry's complete profile definition is published as an immutable
  definition (when the stage lacks it) and the member pins it. When the catalogue extent and
  the file's dimensions disagree beyond 1 mm, the catalogue still wins and the disagreement
  is a listed loss (`DESIGNATION_DIMENSION_MISMATCH`).
- **Otherwise the file's own dimensions**: an I-shape or circular hollow becomes the
  corresponding parametric family, a rectangle profile a centred rectangle, an arbitrary
  polyline a custom section (outer plus cavities), the last point of a closed curve dropped
  since slice 2 (below). No declared area, mass or surface is
  invented: only a catalogue row carries declared values. A section the kernel's own rules
  refuse (for example a web thicker than the flange spacing) skips the member with a loss.
- **One revision per import.** All members are admitted through the straight-member engine
  path (`create_straight_member`, so the kernel evaluates exactly what `create-member`
  would), and all members plus all new profile definitions are published as one revision,
  with the union footprint checked against the engine's write set. The layer engine bounds
  one prepare at 4096 footprint entries and at 1 MiB of input. A member costs eight entries
  (its own and the seven groups its evaluation writes) and a new profile definition two, so
  one import admits at most 511 members by the footprint; the input bound comes first in
  practice (an I-shape member is about 3.5 KB of it: 296 import and 299 are refused, measured
  on 2026-12-25 — slice 1's figure of 1365 counted a member as three entries). A bigger
  delivery is refused as a whole before anything is written, with that bound and the remedy
  named: split the delivery and import it in parts.
- **Identities derive from the file digest and the file order** (`01990000-0000-7000-8000-`
  plus 48 bits: the digest's leading 32 bits over the 16-bit ordinal). The same file always
  resolves to the same identities; re-importing already-imported bytes refuses the members
  it would duplicate (`MEMBER_ALREADY_PRESENT`) instead of doubling them.
- **Replay** follows the ledger: the same operation id with the same request fingerprint (a
  digest over the file digest and the catalogue choice) re-answers from the accepted
  revision; different content under that id is `OP_ID_REUSE`. A replay re-derives its reply
  with the catalogue as it answers now; the fingerprint pins the request, not the catalogue
  files.
- **Materials are not mapped, and no assignment is silent**: members import without a
  material binding, which shows up as unknown mass like any material-less member, and every
  material assignment is a listed loss (`MATERIAL_NOT_IMPORTED`). Mapping materials is
  slice 3.
- **`skipped` counts products, not omissions.** `products` counts every beam, column,
  plate, assembly and proxy seen. `skipped` counts the products omitted from the store. An
  omitted feature — holes or cuts on a member, a material assignment — is a loss that leaves
  the member imported and does not add to `skipped`.

## CLI surface

`import-ifc --source FILE (--store ROOT | --parent DIR --name NAME)` with the common
identity options and the catalogue options. `--parent`/`--name` creates the project the way
`create-project` does when the folder is absent, and opens it when it already is a store —
so a retried import reaches its replay instead of tripping over the existing folder (a
folder that exists and is not a store is refused, as `create-project` refuses it). The empty
first revision is the project's; the import is its second revision, and a refused import
leaves that empty project in place. The reply carries the source facts, the counts, the
capped loss list and the imported members (capped at 256 in the reply; the store holds the
full truth).

## Slice 2: the export round trip (2026-12-25)

`export-ifc` (contract E01 section 6.5, `e02-ifc-export.md` decision 15) writes the section of
every straight member as an `IfcExtrudedAreaSolid` in a second representation beside its
tessellation. The reader above is unchanged: it selects by representation type and returns at
the first solid, so a file of BeamCraft's own reads back with no loss for the body beside it.

- **Catalogue first is what makes it a round trip.** The designation in `ProfileName` answers
  in the catalogue of the import, the member pins the catalogue's definition and its frame is
  the solid's position: the same profile and the same axis, to a micrometre. A rectangle comes
  back by its dimensions, the roll inside the member's placement.
- **An outline returns as a custom section of the same points.** Every family but the I-shape
  and the circular hollow leaves as the kernel's detailed outline; where no catalogue row
  answers for the designation (another environment, a custom section), the mapping builds a
  custom section from it and drops the last point of every closed curve. Without that the
  engine refused the section and the import died as a whole (`INVALID_ARGUMENT`, "a planned
  member was refused by the engine").
- **What is not carried is listed on both sides.** A member with operations keeps the solid of
  its uncut section (`fabrication` among the export's omissions) and returns uncut; a member
  with a section placement or end offsets and a curved beam get no solid
  (`IFC_SECTION_OMITTED`) and are listed losses of the import; materials are not carried, so
  the imported store checks exactly like a source whose members have no material.
- **Proven at 250 members in one import** (engine level) and end to end with ten members of
  six families and a rectangle. The acceptance's thousand in one import is beyond one revision
  (the bound above).

## Out of these slices

Plates and their holes; materials; member holes and cuts; members carried only as
tessellations; skewed extrusions; profile-level placement offsets; one delivery imported as
several revisions. The first three are reported all the same: the import lists each skipped
plate, each material assignment and each member with holes or cuts as a loss (the reading
side above).
