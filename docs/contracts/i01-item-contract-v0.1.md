# I01: item contract

Status: **draft for owner review (2026-12-11).** Task: [I01 #528](https://github.com/Apibim-com/BeamCraft/issues/528),
M6 - PostMVP. The decisions below are the owner's answers of 2026-12-11; the wording is our own.
It is the contract for I02 (read GLB) and I03 (read IFC geometry); it does not implement them.

An **item** is an element whose geometry is a mesh that BeamCraft did not compute. The mesh is read
only; the placement is editable. Only the geometry of a received product becomes an item: no IFC
model is converted into native elements, and every file is untrusted input (`AGENTS.md` §4,
[decisions](../plan/decisions.md)).

No backward compatibility is kept: the contracts named in section 9 are edited in place.

## 1. Decisions

| # | Decision |
|---|----------|
| 1 | The mesh is an authored, immutable asset `MSH_<sha256>`, separate from the derived `GEO_<sha256>` |
| 2 | An item is `/World/Items/ITM_<uuid>`, outside every discipline |
| 3 | The asset holds triangles only, in millimetres, as f64, Z up, right-handed |
| 4 | Volume and mass are never read from a mesh. Quantities we do not compute are entered by the user |
| 5 | `bim:userMassKg` and `bim:userVolumeMm3` exist on any element and never replace a computed value |
| 6 | Item placement is position and rotation only; no scale, no mirror |
| 7 | Limits: at most 250,000 triangles and 128 MiB per asset |
| 8 | A mesh is created in two steps: `StoreMeshAsset`, then `CreateItem` by digest |
| 9 | An item records no source file information; its only link to the mesh is the asset digest |
| 10 | An item is shown in I05 schedules; it has no numbering, no steel BOM row and no assembly |
| 11 | A missing or corrupt asset leaves the item `unresolved` with a reason code |

## 2. The mesh asset

**Content.** An asset is `points` (N vertices of three finite f64, millimetres) and
`faceVertexIndices` (3 per triangle, `u32`). There are no polygons other than triangles, no
normals, no colours, no UVs, no materials and no transform: the importer (I02, I03) converts units
and axes to F04 §3 before it stores the asset, and bakes any scale into `points`.

**Digest.** The asset name is the lowercase hex SHA-256 of the canonical bytes:

```text
"BCMESH1\n"  u32le vertex_count  u32le triangle_count
vertex_count * 3 * f64le    (x, y, z per vertex, in order; -0.0 written as +0.0)
triangle_count * 3 * u32le  (the three vertex indices per triangle, in order)
```

Equal bytes give one asset. No vertex welding, reordering or rounding happens before hashing, so the
digest names exactly what the importer produced.

**Admission** (at `StoreMeshAsset`; every refusal changes nothing):

| Rule | Refusal |
|------|---------|
| `triangle_count` 1 to 250,000; `vertex_count` 3 to 750,000 | `LIMIT_EXCEEDED`, field `mesh_triangles` / `mesh_vertices` |
| Canonical bytes at most 128 MiB | `LIMIT_EXCEEDED`, field `mesh_bytes` |
| Every coordinate finite, absolute value at most 1,000,000,000 mm (F04 §3) | `NON_FINITE_NUMBER` / `LIMIT_EXCEEDED` |
| Every index below `vertex_count` | `INVALID_ARGUMENT`, field `mesh_index` |
| Declared counts match the byte length exactly | `MALFORMED_COMMAND` |

Degenerate triangles, open shells, duplicate vertices and flipped winding are **admitted**: the
mesh is for display and picking, and no engineering claim rests on it. Counts and sizes are checked
before any allocation sized by them.

**Storage.** The asset is `assets/<sha256>.usda`, a standard USD mesh (`points`,
`faceVertexCounts` all 3, `faceVertexIndices`, `extent`), referenced from the project as
`/World/Definitions/Meshes/MSH_<sha256>` (full 64 hex digits). Its bytes are never rewritten.
`StoreMeshAsset` of an existing digest changes nothing and succeeds (idempotent).
An asset that no item references stays until history compaction (U14) removes it.

## 3. The item

| Field / USD mapping | Semantics |
|---------------------|-----------|
| `bim:id` | Immutable element identity (UUIDv7), prim `/World/Items/ITM_<uuid>`, `kind = component` |
| `bim:name` | Label, F04 §3 (1 to 256 bytes, no control characters) |
| `bim:elementKind` | `item`, immutable |
| `bim:mesh` | Relationship to `MSH_<sha256>`; set at creation, never patched |
| Placement | Standard USD Xform on the element root: translation and rotation (unit quaternion). A non-unit rotation or any scale or shear is refused |
| `bim:attr:*` | User attributes (I04), as on any element |
| `bim:userMassKg`, `bim:userVolumeMm3` | Section 5 |

`/World/Items` has `kind = group`. There is no `bim:geometryMode`, profile, material or density, and
no operation records: holes, cuts and parametric inputs are `UNSUPPORTED_PROPERTY` on an item.

**Derived.** The only derived data is the world bounds, computed from the asset extent and the
placement. Volume, mass, area and every shape quantity have status `unsupported`; they are never
estimated from the mesh or its bounding box (F04 §5).

## 4. Commands

| Command / arguments | Atomic behaviour |
|---------------------|------------------|
| `StoreMeshAsset`: mesh (canonical bytes) | Admit the mesh (section 2), write `assets/<sha256>.usda` and the definition prim, return the digest. An existing digest is a no-op. Writes no element |
| `CreateItem`: new_id, name, mesh_digest, placement | Validate an unused ID, an existing asset and the placement; author one item |
| `UpdateElement` on an item | Patch of `name`, `placement` and the user fields of section 5 only. Any other property is `UNSUPPORTED_PROPERTY` |
| `CopyElement` on an item | New item with a fresh ID that references the same asset; the user attributes and user quantities are copied, the asset is shared and never duplicated |
| `DeleteElement` on an item | Removes the element; the asset stays |

`StoreMeshAsset` and `CreateItem` are separate commands and separate undo units. An undo of
`CreateItem` leaves the asset. `StoreMeshAsset` carries the mesh bytes outside the 1 MiB logical
command cap through the blob path of F04 (U05); the cap of section 2 applies there. The logical
`CreateItem` carries only the digest.

Footprints (F04 §8): `StoreMeshAsset` reads and writes the asset digest; `CreateItem` reads the
asset digest and ID absence and writes the new lifecycle and its fields; a placement patch writes
the placement group and invalidates world bounds; `DeleteElement` follows F04 §8.

New refusal fields (codes of F04 §8 are unchanged): `NOT_FOUND` for an unknown `mesh_digest`;
`INTEGRITY_ERROR` when the stored bytes of an asset do not hash to its name.

## 5. User quantities

Any element, native or not, may carry two optional authored fields:

| Field | Type and unit | Rule |
|-------|---------------|------|
| `bim:userMassKg` | f64, kg | Finite, at least zero, at most 1,000,000,000 |
| `bim:userVolumeMm3` | f64, mm3 | Finite, at least zero, at most 1,000,000,000,000,000,000 |

They are set and cleared through `UpdateElement` (`null` clears, absence keeps), are copied by
`CopyElement` and change no computed signature. They record what the user typed: the program does
not check them against geometry. Only the quantities BeamCraft computes itself are native; for
anything else, including every item and every foreign reference, the user enters the weight, the
volume and the names used in tables.

A computed `mass_kg` or `volume_mm3` is **never replaced or filled** by a user value, and a user
value is never summed with a computed one.

## 6. Schedules

I05 gets two standard column tokens beside the computed ones: `user_mass_kg` and
`user_volume_mm3`, each with the usual `total` option. A cell is empty when the field is absent;
absent cells are counted next to the total (`<label>_unknown`) and never enter a sum, exactly as for
I04 attributes. An item row has `kind = item` and its name; its `mark`, `profile`, `material`,
`length_mm`, `area_mm2`, `volume_mm3` and `mass_kg` cells are empty, so the two user columns are the
only quantities an item can show.

Numbering, the steel BOM (E03) and assemblies (A01) do not include items: numbering and the BOM
list no item row, and adding an item to an assembly is `INVALID_ARGUMENT`.

## 7. Unresolved items

When a project is opened and the asset of an item is missing, unreadable or does not hash to its
name, the item is kept and reads as **unresolved** with a reason code:

| Reason | Meaning |
|--------|---------|
| `MESH_MISSING` | No file for the digest |
| `MESH_CORRUPT` | The bytes do not hash to the name or fail admission (section 2) |

An unresolved item still lists its ID, name, placement, attributes and user quantities and can be
renamed, copied, moved and deleted. It has no geometry: bounds are `unknown`, measurements and
picking refuse with `NOT_FOUND`-class diagnostics naming the reason, and it never aborts opening
the project, a revision verify or a command on another element. Nothing is dropped, and no code
path panics (`AGENTS.md` §4).

## 8. Out of scope

- Reading GLB (I02) and IFC geometry (I03), and any units or axis conversion.
- Scale, mirror, mesh editing, materials, textures and per-face data.
- Representation levels (U12) of an item, payload loading (U10) and instancing beyond the shared
  asset.
- Certified volume, mass or numbering of an item.

## 9. Contracts edited with it

Edited in place by the same change, with no amendment and no version note:

- F04 §3 (limits), §4 (kind `item`, fields of sections 3 and 5), §5 (user quantities), §7
  (commands), §8 (refusal fields), §9.
- F10 vocabulary: kind `item`, prefix `ITM`, definition `MSH`, `bim:mesh`, `bim:userMassKg`,
  `bim:userVolumeMm3`, ownership rules.
- [Architecture](../architecture.md): prim hierarchy, `assets/`, definitions.
- [I05 schedules](../design/i05-schedules.md): the two columns of section 6.

## 10. Acceptance

1. `StoreMeshAsset` of a valid mesh twice returns the same digest and one file; the file is never
   rewritten.
2. Each admission rule of section 2 has a refusal case that changes nothing: counts and byte caps,
   a non-finite coordinate, an index out of range, a count that disagrees with the byte length.
3. `CreateItem` with an unknown digest is `NOT_FOUND`; a scaled or sheared placement is refused.
4. An item copies, moves, renames, deletes and undoes like any element; a copy shares the asset
   and the asset is never rewritten.
5. Holes, cuts, profile and material on an item are `UNSUPPORTED_PROPERTY`; volume and mass are
   `unsupported`.
6. A schedule shows an item with its name, attributes and `user_mass_kg`; a native beam with a
   user mass keeps its computed `mass_kg`, and neither enters the other's total.
7. A deleted or altered asset file leaves an `unresolved` item with the right reason; the project
   opens and every other element works.
8. A hostile asset (oversized counts, truncated bytes, NaN coordinates, indices out of range)
   never crashes and never allocates by the declared counts.
