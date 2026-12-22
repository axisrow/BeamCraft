# Steel IFC import — slice 1: members (issue #857)

`import-ifc` turns one received steel IFC4 file into native members of an editable project,
or refuses it as a whole. This slice delivers the member skeleton; the slices plan is pinned
in the issue thread (slice 2: the export round trip; slice 3: plates with holes and the
completed loss list).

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

## Mapping side (`beamcraft-commands::ifc_import`)

- **Catalogue first.** A designation that answers in the catalogue named on the command
  (`--library`/`--environment`/`--user-library`, the same layered `open_lookup` every other
  command uses) wins: that entry's complete profile definition is published as an immutable
  definition (when the stage lacks it) and the member pins it. When the catalogue extent and
  the file's dimensions disagree beyond 1 mm, the catalogue still wins and the disagreement
  is a listed loss (`DESIGNATION_DIMENSION_MISMATCH`).
- **Otherwise the file's own dimensions**: an I-shape or circular hollow becomes the
  corresponding parametric family, a rectangle profile a centred rectangle, an arbitrary
  polyline a custom section (outer plus cavities). No declared area, mass or surface is
  invented: only a catalogue row carries declared values. A section the kernel's own rules
  refuse (for example a web thicker than the flange spacing) skips the member with a loss.
- **One revision per import.** All members are admitted through the straight-member engine
  path (`create_straight_member`, so the kernel evaluates exactly what `create-member`
  would), and all members plus all new profile definitions are published as one revision,
  with the union footprint checked against the engine's write set. The layer engine bounds
  one prepare at 4096 changes; a member costs three, so one import admits at most 1365
  members and a bigger delivery is refused as a whole with that bound named.
- **Identities derive from the file digest and the file order** (`01990000-0000-7000-8000-`
  plus 48 bits: the digest's leading 32 bits over the 16-bit ordinal). The same file always
  resolves to the same identities; re-importing already-imported bytes refuses the members
  it would duplicate (`MEMBER_ALREADY_PRESENT`) instead of doubling them.
- **Replay** follows the ledger: the same operation id with the same request fingerprint (a
  digest over the file digest and the catalogue choice) re-answers from the accepted
  revision; different content under that id is `OP_ID_REUSE`. A replay re-derives its reply
  with the catalogue as it answers now; the fingerprint pins the request, not the catalogue
  files.
- **Materials are not mapped in this slice**: members import without a material binding,
  which shows up as unknown mass like any material-less member. This is a documented limit,
  revisited in slice 3.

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

## Out of this slice

Plates and their holes; materials; members carried only as tessellations; skewed
extrusions; profile-level placement offsets; the round trip with `export-ifc` (slice 2).
