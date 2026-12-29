# Owner decisions

Decisions that shape the plan, newest first. Each names its date and, where one exists, the
document that records it in detail. A later decision overrides an earlier one where they differ.
Open questions are at the end.

## 2026-12-28

- **Deleting a workshop weld takes the part out of the assembly
  ([#844](https://github.com/Apibim-com/BeamCraft/issues/844)).** This replaces the rule that the
  assembly stays. The rule is in
  [the weld assembly amendment](../contracts/f04-weld-assembly-amendment-draft-v0.1.md), section 2.
- **An assembly has properties of its own, and no list in the project browser (#844).** Selecting an
  assembly shows its name, numbering series, parts and mass, not what its parts have in common. The
  name, the prefix and the start number belong to that one assembly.
  Lists of assemblies belong to the schedules.
  Edit in those properties opens the assembly itself, and a click in the view changes it at once.
- **Dissolving an assembly deletes its workshop welds (#844).** Site welds and the welds inside a
  sub-assembly stay.
- **Snapping has no master switch.** The snap switches of the status bar say what is snapped to; with
  all of them off nothing is. The Details button left the status bar; the window opens from the ribbon.
- **Axes of the work plane.** The corner of a view shows the axes of the work plane, and X, Y and Z
  in Move, Copy, Rotate, Mirror and Array mean these axes, never those of the view.
- **One place for messages.** Every error, warning, state and hint of the model window shows in the
  bottom-left corner of the status bar, one at a time and the most urgent first. An error takes the
  place of the selection count. The panels show no message of their own; separate windows keep theirs.
- **Array by distances, and move or copy by rotation and mirror
  ([#845](https://github.com/Apibim-com/BeamCraft/issues/845)).** A linear array is described by
  its distances, written as on a grid (`2*5000 3000`), not by a count and one spacing. Move and Copy
  also rotate and mirror the whole selection with its bolts. Details are in
  [the T03 note](../design/t03-transform-ops.md).

## 2026-12-27

- **Weld types with penetration (A15, [#843](https://github.com/Apibim-com/BeamCraft/issues/843)).**
  Beside the fillet weld the engine has the groove welds square, V, bevel, U and J, single or double,
  with full or partial penetration, and the window lets the user choose them. They are named by the
  shape of the edges, which ISO 2553 and AWS A2.4 share, so one model serves Europe and the USA. The
  rules are in the [weld note](../design/a15-weld-geometry.md).
- **Groove welds cut the edges of their parts, and edges have a chamfer tool (A13, A15).** A groove
  weld cuts its groove into the parts, and the cuts change and go with the weld. A chamfer along any
  straight edge is a tool of its own. The rules are in the
  [weld note](../design/a15-weld-geometry.md) and the
  [fabrication note](../design/a13-fabrications.md#edge-cuts).

## 2026-12-26

- **No bound of one authored batch moves in the fork; the contract goes upstream.** Owner
  decision on the two bounds of the layer engine that hold a document of `import-elements` under
  the 512 elements of the footprint ([#854](https://github.com/axisrow/BeamCraft/issues/854),
  slice 3): its observed footprint of one batch, 4,096 entries, where a plate costs 10 and a
  plate of a body of its own 12 while `Footprint::for_create` declares 8, and its 1 MiB of
  authored change, which holes and bolt groups spend faster than plates. The
  [decision as the thread of #854 records
  it](https://github.com/axisrow/BeamCraft/issues/854#issuecomment-8081119142): "No bound moves
  in the fork; both stay as they are. The slice closes against the documented bound, and the
  contract is handed to upstream". The measurements and the questions for the maintainer, which
  bound should govern one batch, what a created plate should cost, and whether the byte bound
  should follow the footprint, are in
  [Apibim-com/BeamCraft#973](https://github.com/Apibim-com/BeamCraft/issues/973); the thread of
  [#865](https://github.com/axisrow/BeamCraft/issues/865#issuecomment-8081119830) records the
  same decision for wall 3. The bounds as they hold are in
  [`issue-854-import-elements.md`](../design/issue-854-import-elements.md).

## 2026-12-25

- **The footprint cap of one revision stays: a document of `import-elements` creates at most 512
  elements.** Owner decision on the question of the plan of slice 3 of
  [#854](https://github.com/axisrow/BeamCraft/issues/854): the acceptance asked for 1,000 elements
  in one revision, and the standing cap of F04 admits 512 plates (4,096 entries, 8 for a created
  element), or 409 to 512 bolt groups or welds. The
  [question](https://github.com/axisrow/BeamCraft/issues/854#issuecomment-8044098962) put two
  roads, the cap, or a lift of the cap for bulk imports, which is a change to the F04 section 8
  contract. The [answer](https://github.com/axisrow/BeamCraft/issues/854#issuecomment-8057946545)
  was: "the cap stays, variant (a). One document creates at most 512 elements." A larger document
  is refused as a whole before any work, with the bound named. See
  [`issue-854-import-elements.md`](../design/issue-854-import-elements.md).

## 2026-12-24

- **A journal intent lists only the blobs its accepted base does not already protect.** Owner
  decision on the journal-cap wall of
  [#865](https://github.com/axisrow/BeamCraft/issues/865), drafted by the owner in
  [#892](https://github.com/axisrow/BeamCraft/pull/892): since U15 a revision names one
  derived layer per element, so the intent of every commit listed the digest of every layer
  of the new revision and the 16 MiB ledger grew with the store (about 75 one-element writes
  at 3,400 elements, against the "about 20,000 commits" of the U07 note). The `L1 intent`
  record keeps its form and lists the distinct candidate layer and evidence digests that are
  absent from the accepted base, or one candidate digest when everything is reused, because
  the record needs a nonempty list. A blob the base references is protected without being
  listed: recovery counts the references of every retained manifest, and U14 refuses a
  compaction while a commit runs or an intent is open. Ledgers written before the decision
  stay valid. The byte, line and open-intent caps, the commit order and the outcome semantics
  are unchanged, so the cap counts commits again instead of elements; the `definitions`
  `used_by` list and the 4,096-entry footprint cap stay open.

- **Weld line, types and edits in the window (A15, [#843](https://github.com/Apibim-com/BeamCraft/issues/843)).**
  The line of a weld is found automatically where its two parts meet, and the user can instead
  give it by two points for a partial weld. The weld types are fillet and square butt, without edge
  preparation. When a welded part moves, a weld found from the contact is derived again in the same
  revision; if the parts no longer meet, the weld stays as a link without a line or a solid and the
  move is not blocked. The attributes are in the
  [domain vocabulary](../contracts/f10-domain-vocabulary-v0.1.md) section 2.2 and the command rules in
  [F04](../contracts/f04-model-and-commands-v0.1.md).

## 2026-12-23

- **Write replies carry `layer_count`, not the layer list; the list is the `open-revision`
  answer.** Owner decision on the reply-wall slice of
  [#865](https://github.com/axisrow/BeamCraft/issues/865), taking option (a) of the issue's
  slice-3 comment: a revision of a U15 store lists one derived layer per element, so the
  `layers` array a write reply carried grew with the element count and pushed every large
  write over the shared reply budget (1 MiB of text, 65 536 tokens) near 3,400 elements —
  the store ceiling the issue measured. The compact revision names `layer_count` beside the
  unchanged `manifest_digest`; `open-revision` keeps the full list with its schema report,
  so the detail stays a read, not a default cost. Receivers that read per-layer digests from
  a command reply (the fork's own tests did) read them from `open-revision` instead; the
  native UI reads layers in process and never did. The narrower walls of the same slice-3
  comment — the `definitions` `used_by` list and the 4,096-entry footprint cap of
  `array-linear` — stay open, as do the read-side reply ceilings and the journal cap.

## 2026-12-15

- **The USA MC shapes take the Nucor-Yamato catalog's metric names and availability, and
  ride the parallel-flange channel family with no slope.** Owner decision on the fourth USA
  profiles slice ([#708](https://github.com/axisrow/BeamCraft/issues/708)), reopening what
  the 2026-11-25 S and C decision held: "a source that prints their slope, or an owner
  convention declaring one, reopens them". The catalog is admitted for the MC shapes on the
  L decision's terms — the designations are its metric names with the spaces dropped
  (`MC460x86`), catalog availability is the availability filter (thirteen MC rows in three
  groups; every other row of Annex A2 table A2.6 stays `NOT_FOUND`), and the fillet radius
  R is its, under the General Notes - 6 theoretical-radius caveat. The slope convention is
  the new half: the catalog's general notes state that the slope of the inside flange
  surfaces of MC shapes varies and print no per-row value, so no slope is carried — the
  rows ride the `channel` family, whose parameters carry no slope, instead of inventing a
  value the sources contradict. The catalog rolls no M shape at all, so the annex's M table
  ships nothing under the same filter. The dimensions, areas and masses stay the standard's
  own SI column (table A2.6), re-entered as every slice re-entered theirs; the
  parallel-flange closed form stays within one percent of every declared area. See
  [usa-astm-a6-mc-profiles.md](../design/usa-astm-a6-mc-profiles.md).

- **Canada ships its own fastener set from the admitted RCSC 2025 source, and nothing new
  from the paid Canadian standards.** Decision on the Canada fastener slice
  ([#709](https://github.com/axisrow/BeamCraft/issues/709)), scoping the maintainer verdict
  of 2026-12-13 on upstream [#882](https://github.com/Apibim-com/BeamCraft/issues/882)
  ("build separate catalogs by manually entering nominal dimensions from verified
  standards"): the `canada` environment gains the eighteen F3125 A325/A490 heavy hex rows
  of the public RCSC 2025 specification — the USA pack's admitted source, re-entered value
  for value, the Canadian framing being that CISC notes new bolts comply with F3125. The
  metric A325M/A490M series (dimensions per the paid ASME B18.2.6), the CSA S16 hole table
  and the non-weldable G40.21 grade categories stay `NOT_FOUND`: their standards are paid
  with no admitted public copy, and the standing rule holds — licence doubt ships nothing
  and the design note records the gap. See [canada-rcsc-fasteners.md](../design/canada-rcsc-fasteners.md).

## 2026-12-13

- **The Canada CSA-marked W sizes enter from the Nucor-Yamato catalog's CSA marking.**
  Maintainer decision of 2026-12-13 on the regional policy question
  ([#882](https://github.com/Apibim-com/BeamCraft/issues/882)), applied by this slice:
  BeamCraft builds its own regional environments, the kernel stores and computes
  millimetres with exact inch-to-millimetre conversion at the input and display edges, and
  the USA and Canada catalogs stay separate, entered by hand from verified standards whose
  distribution is verifiable. For Canada the verified, distribution-permitted source of the
  Canadian-market W rows is the Nucor-Yamato Structural Shapes catalog — already admitted
  with attribution and already the packs' radius source — whose size list and dimension
  pages mark exactly four W sizes for CSA G40.21 (W610x91, W610x84, W460x67, W460x61, each
  beside its EDI inch name). The rows' values are the catalog's own metric pages, because
  the openly readable edition of the standard the assortment follows (A6/A6M-05a) does not
  carry them and CSA G40.21 itself is a paid standard that was not read; CISC stays barred.
  See [canada-csa-g4021-profiles.md](../design/canada-csa-g4021-profiles.md).

## 2026-12-12

- **IFC4 reference conversion and IFClite licence exception.** The MVP supports IFC4 for
  read-only IFC reference conversion (E04/X05, [#527](https://github.com/Apibim-com/BeamCraft/issues/527)).
  The owner approved an `MPL-2.0` exception for the four official IFClite Rust packages at
  version `33.0.0` listed in [`ATTRIBUTION.md`](../../ATTRIBUTION.md#ifclite-licence-exception).
  Evaluate the Rust USD exporter for this workflow and validate the conversion and dependency
  graph before integration. The exception applies to reference conversion.
  In the first stage, one IFC4 delivery produces one read-only USD reference that the user can
  model against. The original IFC stays in the user-managed project attachments under U23.
  The reference keeps a conversion report listing which parts of the model were loaded and
  which were skipped.
  The MVP file-size ceilings are 500 MiB (524,288,000 bytes) for the input IFC and 500 MiB
  for the converted USD reference, measured separately. The conversion, validation and storage
  paths must support both ceilings with bounded resource use.
  After attachment, the user refreshes the reference explicitly. Refresh reads the current IFC
  from the attachment and rebuilds the reference scene and conversion report. The MVP does
  not persist a digest of the original IFC, per-object source evidence or cross-delivery
  identity mappings. See the [F12 MVP scope](../contracts/f12-external-reference-workflow-v0.1.md#mvp-ifc4-reference-loading).

- **Configurable drawing fonts in the MVP (D05).** The drawing font setting offers Liberation
  Sans and Arial in the MVP ([#954](https://github.com/Apibim-com/BeamCraft/issues/954)). Bundle
  unmodified Liberation Sans 2.1.5 under `OFL-1.1` as the default, with its licence, notices and
  attribution. Offer Arial through a licensed local installation. Additional families are
  post-MVP. Set the SVG drawing export limit to 50 MiB per file. The
  [D05 design note](../design/d05-drawing-sheets.md#mvp-drawing-font-setting) records the
  export and configuration requirements.

- **Modeling geometry tolerance of 0.1 mm.** Use 0.1 mm for millimetre-valued modeling
  tolerances ([#769](https://github.com/Apibim-com/BeamCraft/issues/769)). Apply this first
  to the default chord deviation for curved members, including long arcs. Use the affected
  geometry contracts to record how the tolerance applies and version the policy when changing
  runtime behavior. See the [P13 design note](../design/p13-curved-members.md#quantities-and-representation).

- **Section orientation near vertical (F06).** Keep `eps_par = 1e-6` under tolerance policy 3
  ([#864](https://github.com/Apibim-com/BeamCraft/issues/864)). The default section orientation
  can jump at the threshold. Set an explicit roll about the member axis when the drawing
  or model requires a particular section orientation. See the
  [worked example in F06](../contracts/f06-geometry-contract-v0.1.md#4-tolerance-and-degeneracy-policy).

## 2026-12-11

- **The South Africa pack adds the locally stocked UB and UC series beside its IPE series.**
  Owner decision on [#714](https://github.com/Apibim-com/BeamCraft/issues/714), adopting the
  direction the 2026-12-06 maintainer-thread comment recorded: keep the shipped IPE rows, add
  UB and UC sizes verified against South African suppliers first, treat PFC as a separate later
  slice, defer UBP until a local assortment is verified, and retain the SANS 50025:2009 grade
  sets as the material baseline. The series question the 2026-11-23 slice left open — BS UB/UC
  designations, EN re-designations, or both — collapses into one declared standard: the
  2026-12-11 research pass on the issue found UB, UC, UBP, PFC and J all carried by
  EN 10365 (2017 edition, the same declared standard as the pack's IPE rows), so a «BS 4
  origin» is needed neither for naming nor for admission. The slice ships the EN 10365:2017 UB
  and UC rows the South African stockists list as stocked (verified against Argon Steel,
  Stewarts & Lloyds and Macsteel Trading; the ON REQUEST and enquiry-only rows stay out), and
  a designation outside that stocked list stays `NOT_FOUND`. IPEAA stays excluded: a distinct
  section of the same nominal size whose mass is 17 to 22 percent lighter, so it can never
  alias onto an IPE row and needs its own admitted source or absence. The EN 10025:2019
  edition question stays open, exactly as it is.

- **The USA L shapes take the Nucor-Yamato catalog's metric names, and the catalog's
  availability with them.** Owner decision on the third USA profiles slice
  ([#708](https://github.com/Apibim-com/BeamCraft/issues/708)), the form the S and C slice
  left open: the `usa` environment's L designations are the metric names the Nucor-Yamato
  Structural Shapes catalog prints, with the spaces dropped (`L203x203x28.6`), the
  lowercase-`x` form its size list and metric pages use. The catalog permits reproduction
  with attribution (its General Notes - 2: the latest revision date and Nucor-Yamato Steel
  Company named as the source), so naming the rows from it is admitted, and the designations
  being the catalog's makes the same catalog the availability filter — a size or thickness
  of ASTM A6/A6M-05a Annex A2 tables A2.7 and A2.8 the catalog does not roll stays
  `NOT_FOUND` — and the fillet-radius source, under the General Notes - 6 caveat that R is
  the theoretical radius of Nucor-Yamato and may vary from those of other producers. The
  dimensions, areas and masses stay the standard's own SI column, re-entered as the earlier
  slices re-entered theirs. See
  [usa-astm-a6-l-profiles.md](../design/usa-astm-a6-l-profiles.md).

## 2026-11-30

- **Restore process isolation for model operations in both native clients.** Issue
  [#907](https://github.com/Apibim-com/BeamCraft/issues/907) supersedes U17's
  in-process placement. The CLI and native UI call shared typed operations through
  a separately packaged Rust worker. The worker retains the pure-Rust layer engine,
  manifest verification and parser budgets. Its private pipe protocol carries no CLI
  invocations. Existing store formats, stable refusal codes and publication semantics
  continue to apply during the migration.

## 2026-11-25

- **USA S and C shapes ride the printed slope on the same footing as the W and HP slice; M and
  MC wait for a source that prints their slope.** Decision on the second USA profiles slice
  (#708), taken under the standing analogy rule (a convention the landed pack already carries
  extends to the same annex's sibling tables): the `usa` environment's second profile library
  ships the 28 S shapes (table A2.2, the `tapered_i` family) and 31 C shapes (table A2.5, the
  `tapered_c` family) of ASTM A6/A6M-05a Annex A2, re-entered by hand from the same two public
  copies the W and HP rows were read from, with the root radius from the Nucor-Yamato catalog
  for the 17 S and 6 C shapes it rolls and a sharp corner for the others, a sharp toe on every
  row (no admitted source prints a toe radius), and `k = 1/6` on every row — the
  "approximately 16 2/3 %" slope the standard's own terminology prints for S and C (3.1.2.5,
  3.1.2.7) and the catalog's general notes repeat. The designations stay in the EDI inch form
  of the `usa` pack. The M shapes (A6 lists 22 with SI values) and MC shapes (41) stay
  `NOT_FOUND`: both tapered families need the slope, A6's terminology prints none for M (it
  defines them only as shapes that cannot be classified as W, S or HP), the catalog states the
  MC slope "varies" and prints no per-row value, and neither storing a false parallel-flange
  `k = 0` nor deriving a slope from the catalog's detailing distances is pack discipline. A
  source that prints a per-row M or MC slope, or an owner convention declaring one, reopens
  them. The design note is
  [`usa-astm-a6-s-c-profiles.md`](../design/usa-astm-a6-s-c-profiles.md).

## 2026-11-24

- **South America profile geometry is the A6/A6M-05a W imports, named in the standard's
  metric designations.** Owner decision of 2026-11-24 on the South America pack (#711,
  completing the pack the decision of 2026-11-23 defined): the `south-america` environment
  gains a profile library with the W-shape series of ASTM A6/A6M-05a Annex A2 — the route
  the 2026-11-23 decision deferred to, since NCh203.Of2006 covers material requirements
  only and Chilean W shapes are imports with no national section standard. The rows are
  the USA pack's re-entered SI-column facts, value for value, with the root radius from
  the Nucor-Yamato catalog as there; the declared standard on every row stays
  `ASTM A6/A6M-05a` and is a provenance statement, not a currency claim. The designations
  are the standard's own metric ones (`W310x60`), the form the route direction names for
  the regional producer print — the asked verification on the CINTAC public pages found no
  Chilean producer print to override it: CINTAC lists no W shapes at all and the Aceros
  AZA catalog carries angle and Estrella profiles only, so no Chilean print shows a form.
  No public Chilean source lists the imported W assortment either, so the pack ships the
  declared edition's complete W series rather than an invented availability subset, and
  the HP shapes stay `NOT_FOUND`. The standard prints one metric designation for two rows
  (W920 X 345 for W 36 X 231 and W 36 X 232), so those two keep their EDI inch
  designations and the collision designation names no row. An admitted availability or
  HP source enters under the standing pack discipline in its own slice and never edits
  these rows in place. The design note is
  [`south-america-a6-w-profiles.md`](../design/south-america-a6-w-profiles.md).

- **The Philippines pack is the A6 geometry alias plus the ESC-verified grade bindings.**
  Decision of 2026-11-24 on the Philippines regional pack (#713, part of #649), taken under the
  standing pack discipline and the sourcing principle once the USA admission decisions it waits
  on had landed (2026-10-18 profile route, in force since the `usa` A6 slice): the
  `philippines` environment ships the thin alias the issue anticipates — the 285 ASTM
  A6/A6M-05a W and HP rows of the `usa` pack re-declared unchanged (EDI inch designations,
  Nucor-Yamato radii) — beside one material library binding the grade designations the ESC
  Steel Philippines wide-flange page names (escsteelstructures.ph): ASTM A36 and the complete
  A572 strength-grade set under the `usa` pack's editions (A36/A36M-19, A572/A572M-21), the EN
  10025-2:2019 grade set the `europe` pack re-entered (ESC names the BS publication of the same
  EN), SS400 of JIS G 3101:2015, SM400A/B/C, SM490A/B/C and SM490YA/YB of JIS G 3106:2020 (the
  edition the public English copy prints; its foreword replaces G 3106:2017), and SN400A/B/C
  and SN490B/C of JIS G 3136:2012 — that standard's complete set, SN490A is no grade of it.
  The geometry stays the A6 facts because ESC, the regional evidence, prints no section
  designations and no dimension tables (verified 2026-11-24): it is the verification of the
  environment, never a table source, and nothing is invented for the region. ESC prints no
  editions either, so every row declares the best publicly documented edition of its standard
  on the GOST 26020-83 stance (a provenance statement, not a currency claim); a designation
  whose standard has no publicly documented edition ships no row. The KS D 3503 (SS400) and
  KS D 3515 (SM400A, SM400B, SM490A, SM490B) the page names carry the same designation strings
  the JIS rows ship, so they would add no row, and their editions had no public documentation
  at the retrieval date — no KS row is declared, and the fact is recorded here and in
  `ATTRIBUTION.md`. Not in the pack: A992 (ESC does not name it for the region), the SM520 and
  SM570 and SS330/SS490/SS540 grades the full JIS sets carry but ESC does not name, S450J0
  (deleted in the 2019 EN revision), the metric designation forms of the shipped rows and
  fasteners (#708 carries the fastener set). NSCP referencing stays an engineering-rule matter:
  the code names the sections, it is no catalogue source.
- **The Brazil pack ships the A6 assortment under the producers' metric designations and the
  national standard they declare; the producers stay cross-check-only.** The 2026-11-23 Brazil
  route (the sourcing principle and the A6 decision above, applied to #710) lands as the
  `brazil` environment's first slice: the W and HP shapes of the A6/A6M-05a Annex A2
  assortment — the `usa` pack's verified rows, value for value — declared `ABNT NBR 15980:2024`
  on every row, the current edition of the national standard whose W/HP content is that
  assortment and which both regional producers print for these dimensions (verified against
  Gerdau's own catalog of 09/26, which declares the dimensions per "ABNT NBR 15980 e ASTM
  A6/A6M" and maps A6 table A2.1 to NBR 15980 table A.4, and Gerdau's 2018 table naming the
  2011 edition of the same declaration; ArcelorMittal Brasil names the 2024 edition per the
  #877 research, and its JS-gated catalogue PDF was not downloaded or read). The producer
  catalogs grant no reproduction right (ArcelorMittal reserves its content; Gerdau grants
  none): they are designation-form, availability and cross-check sources only, and no table is
  copied from them. Nothing is purchased: the official NBR 15980:2024 text stays buy-deferred
  until a slice needs NBR-specific content. The designations take the producers' print form
  «W 310 x 60,0» (one decimal, decimal comma), which Gerdau's own tables confirm byte for byte
  on the 106 rows they roll. The annex prints one SI designation for two of its shapes (W920
  X 345 for W36X231 and W36X232); the designation names W36X232 — the shape the Nucor-Yamato
  size list rolls and prints under it — and W36X231 stays `NOT_FOUND` until a source
  distinguishes them. Materials are not in the slice: NBR 7007 is a named candidate, no
  national grade source is admitted, the environment lists no material library and every grade
  is `NOT_FOUND`. [Design note](../design/brazil-abnt-nbr-15980-profiles.md).

- **NBR 7007 is admitted for the Brazil grade pack per the EN 10365/CEN precedent — the same
  footing as every shipped pack — and the grades slice closes #710.** Owner decision of
  2026-11-24: the shipped packs already re-enter facts — route (a), BeamCraft's own data, no
  text or table copied, values from public copies — from standards owned by private
  associations (CEN for the EN 10365 packs of `europe`, `middle-east` and `south-africa`, BIS
  for the IS packs of `india`, Standards Australia for the AS/NZS packs of `australia`), so
  NBR 7007 (ABNT) is the same class and the same footing as every shipped pack. The 2026-11-23
  state-owned principle governs the upstream coverage mandate, not the pack data practice. The
  official text stays unpurchased, and the rows are the grade designations the open public
  listings corroborate, declared with the edition the listings name (the 2022 edition, October
  2022, vigente, pinned from the public listing of the ABNT catalogue). Four grades ship —
  MR 250, AR 350, AR 350 COR and AR 415 — in the spaced designation form the listings print;
  the compact unspaced spellings of the current Gerdau print stay `NOT_FOUND`, as do the ASTM
  names of the producers' equivalence mappings (the relations are not aliases, as the NCh203
  pack ruled) and the BR 190 light grade one standards-database listing names with no producer
  corroboration. With the profile pack of the same date, the #710 acceptance — the producers'
  tables and the ABNT grades — is covered; the remaining families (angles, flat bars, channels,
  S and M shapes) and edition bumps stay under the standing pack discipline, each with its own
  source decision. [Design note](../design/brazil-abnt-nbr-15980-profiles.md).

## 2026-11-23

- **Canada is the ASTM A6/A6M assortment under metric designations; CISC is not a source.**
  Owner decision of 2026-11-23 on the Canada pack (#709), from the data-source decision memo of
  the same date: the `canada` environment's W and HP libraries carry the same ASTM A6/A6M-05a
  rows as the `usa` environment, re-entered by hand as BeamCraft's own data from the same two
  public copies of the standard, with the Nucor-Yamato catalog as the root-radius source, and
  every row declares `ASTM A6/A6M-05a`. The designations are the metric form the standard's
  Annex A2 prints for each row (W310x60 — the table's designation with its spaces dropped and
  the separator spelled in the lowercase form Canadian practice and the Nucor-Yamato catalog
  print), and the EDI inch designation ships beside it as the alias entry of the same row, so
  both names resolve; the library format has no alias field, so a row is one entry per name
  ([design note](../design/canada-astm-a6-profiles.md)). The declared tables print W920 X 345
  for two distinct rows (W36X231 and W36X232); the metric name is carried once, for the row the
  table prints first, and W36X232 answers through its inch alias. CISC publications and web
  content are not an admitted source: the [CISC Terms of Use](https://www.cisc-icca.ca/terms-of-use)
  state that "no one has permission to copy, redistribute, reproduce or republish in any form"
  its information; CISC material may be read to learn which shapes the Canadian market stocks,
  never for values. No producer availability cross-check is admitted yet; it follows in a later
  slice if a Canadian producer's public catalogue is admitted. CSA G40.20/G40.21 remains the
  steel, shipped as the #702 material pack; no grade rows ship in this slice. Canadian HSS and
  the Canadian bolt and hole rules are a separate decision.

- **The Middle East pack is a curated EN+ASTM mix, re-entered from the declared standards.**
  Owner decision of 2026-11-23, resolving the content question of the Middle East regional pack
  (#712, part of #649) in the direction of upstream #877 (comment 7087135753): the `middle-east`
  environment ships the EN 10365:2017 sections — the IPE, HEA and HEB rows of the `europe` pack,
  carried over unchanged and declared `EN 10365:2017` on every entry — beside the ASTM grades
  A36, A572 and A992, and none of the BS, American or Australian series. The data route is own
  re-entry from the declared standards: the EN rows are the same facts the `europe` pack already
  re-entered and verified, and the grade rows are the designations the `usa` pack ships, each
  declared with the edition the regional producer prints on its grade rows (ASTM A36/A36M-19,
  A572/A572M-21 and A992/A992M-20). The EMSTEEL Heavy Sections catalogue
  (emsteel.com/pdf/2025/05/heavy-section.pdf, retrieved 2026-11-23) is admitted as a cross-check
  source only: it confirms the shipped rows and the editions, and no table is copied from it.
  A family the pack holds no re-entered table for is not invented: the HL, HD and HP series and
  the HEA/HEB sizes above 600 stay `NOT_FOUND` until a slice re-enters them under the standing
  pack discipline. The edition stance follows the GOST 26020-83 row of 2026-11-16: the declared
  edition is the one whose public tables the rows were verified against and the one the
  producer declares, so the pack stays on EN 10365:2017. EN 10365:2026 supersedes that edition
  (approved by CEN on 2026-04-27, national implementation due by 2027-01); moving the EN series
  to it is a separate owner decision, taken under the standing pack discipline, and never edits
  the existing rows in place. Fasteners are not part of the pack (#708 carries the fastener set).

- **The South America pack starts as a grades-only `south-america` environment with the national
  grades of NCh203.Of2006.** Owner decision of 2026-11-23 on the South America pack (#711): act
  and document in detail, from open online sources only — nothing is purchased, and every source
  is linked in `ATTRIBUTION.md`. The region's research found one national standard admitted under
  the maintainer's national-standards principle: NCh203.Of2006, *Acero para uso estructural -
  Requisitos*, the official Chilean standard for structural steel, which
  [Decreto 231 of the Ministry of Public Works](https://www.bcn.cl/leychile/navegar?idNorma=249463)
  declared an official norm of the Republic in 2006, annulling NCh203.Of77 and NCh1159.Of77. Peru
  and Colombia name ASTM in their regulations, and the section standards of Argentina (IRAM) and
  Colombia (ICONTEC) belong to private bodies the state recognises: state-recognised is not
  state-owned, so those standards do not enter under the principle. The pack therefore takes the
  shape the loader already admits for `usa` and `canada` (#697), one material library and no
  profile library, and carries the standard's own designations — the steel type letter (A, M, Y),
  the minimum yield strength in MPa and the class ES (general construction) or ESP (constructions
  under dynamic loads): A240ES, A270ES, A345ES, M345ES, Y345ES, A250ESP and A345ESP. They are
  national rows, not ASTM aliases: the relations the standard's informative Annex C draws to ASTM
  A36 and A572 Grade 50 are conditional on verifying further requirements, so an ASTM name would
  claim an equivalence the standard does not grant. The declared edition is NCh203.Of2006, the
  edition every source read names. The standard's text is published by INN; the designations were
  read from a public technical manual that reproduces the standard's two classification tables
  and cross-checked against Chilean producer and industry documents, with M345ES and Y345ES
  resting on that table alone. Profiles are deferred: they follow when the #708 route (the public
  ASTM A6/A6M tables) lands. The design note is
  [`blank-environment.md`](../design/blank-environment.md).

- **USA profile geometry comes from ASTM A6/A6M, not from AISC.** Owner decision: the `usa`
  environment's rolled-shape libraries re-enter, by hand as BeamCraft's own data, the nominal
  dimensions, areas and masses of ASTM A6/A6M Annex A2, the route every shipped regional pack
  takes (facts of a public standard, with the standard and its edition recorded). No standard is
  bought: the declared edition is the edition of the public copy the rows were read from, for
  the first slice A6/A6M-05a (W and HP shapes, [design note](../design/usa-astm-a6-profiles.md)),
  and the declared edition is a provenance statement, not a claim that it is current, as for
  GOST 26020-83 on 2026-11-16. The AISC Shapes Database and the AISC Manual tables are not an
  admitted source for catalogue data, neither as copied or converted tables nor as cross-checks:
  aisc.org grants "personal, internal and noncommercial" use only and forbids distribution and
  derivative works ([AISC Terms & Conditions §5](https://www.aisc.org/aisc/about-aisc/terms-conditions)),
  and the database itself carries no licence. AISC specifications remain engineering-rule
  sources under `AGENTS.md` §2. The values are the standard's own SI column (A6/A6M, Annex A2);
  a pack converts and rounds nothing. A value a source prints only in inches is converted
  exactly (x 25.4) and the pack says so. The root radius, which A6/A6M does not print, is taken
  from the Nucor-Yamato Steel Structural Shapes catalog, which permits reproduction when the
  revision date and Nucor-Yamato Steel Company are named as the source
  ([catalog](https://nucoryamato.com/staticdata/catalog.pdf)); that catalog is also the row
  cross-check. `declared_area_warning` is expected on part of the ASTM rows under either area
  convention and is not a pack defect there (the decision of 2026-10-18). HSS, tees and the
  sloped-flange families wait for their own source decisions.
- **Sourcing principle for regional packs.** Owner decision: national standards whose owner is
  the state are usable. The standards of private publishers enter a pack only through an open
  public copy of the official text or through a producer catalog that expressly permits its
  use. No pack purchases a standard. Every source a pack takes a value from is linked in the
  documentation with its edition or revision and the retrieval date, in `ATTRIBUTION.md` and in
  the pack's design note.

- **The South Africa pack ships the IPE series under EN 10365:2017 and the SANS 50025 grade
  sets.** The series decision of the South Africa pack (#714, one of the regional packs of the
  2026-10-27 coverage decision) is taken for its first slice, following the owner direction on
  upstream #877 (SANS 50025 / EN 10025 for grades, DIN 1025 for the IPE series; independently
  sourced data, a permitted licence and attribution per dataset) and the sourcing principle
  above: SANS 50025 is a national standard, and every source the pack takes a value from is
  linked in `ATTRIBUTION.md` and in the design note
  ([`blank-environment.md`](../design/blank-environment.md)):
  - *Sections:* the IPE series, IPE 100 to IPE 600, with `steel:profile:standard =
    "EN 10365:2017"` on every row. DIN 1025-5 (the IPE part, commonly cited as 1994-03) is
    superseded by EN 10365:2017, which carries the IPE series, so the live EN string is the
    declared standard and the rows are the `europe` pack's IPE rows, value for value.
  - *Materials:* the structural grade sets of SANS 50025-2, -3 and -4, declared per row as the
    2009 SANS editions (`SANS 50025-2:2009`, `SANS 50025-3:2009`, `SANS 50025-4:2009`). The
    2009 SANS parts are the national adoptions of the EN 10025 2004 editions (SANS 50025-2:2009
    states its identical implementation of EN 10025-2:2004 and EN corrigendum 1:2005), so the
    pack ships the 2004 grade sets: S450J0 is in, and the grades the 2019 EN revision added —
    the S460 JR, J0, J2 and K2 qualities, S500J0, S500M and S500ML — stay `NOT_FOUND`. EN 10025
    parts 2, 3 and 4 have since been revised to 2019; whether the pack follows is a future
    edition decision, taken as its own PR that never edits the existing rows in place.
  - *Not in this slice:* the BS UB/UC series (with UBP and PFC) that South African practice also
    uses. The direction names the IPE series only, so the series question of #714 — BS UB/UC,
    the EN re-designations or both — stays open for those families, and UB, UC, UBP and PFC
    designations are `NOT_FOUND` until the owner decides. ArcelorMittal South Africa's I-sections
    catalogue is a cross-check source only (no table is copied from it); fasteners are out of
    scope (#708).

## 2026-11-22

- **The completed Apple USD Tools run is the macOS interoperability evidence for N03, and is
  sufficient for that acceptance item.** Owner decision on
  [#476](https://github.com/Apibim-com/BeamCraft/issues/476): the differential run of 2026-11-05
  (Apple USD Tools 0.25.11 against `openusd` 0.8.0, recorded in
  [`usd-sdk-differential.md`](../design/usd-sdk-differential.md)) needs no further macOS work.
  For Omniverse interoperability, use a supported Windows or Linux setup. The LEW-05
  cross-platform SHA-256 comparison is run manually, one run per platform — never a CI gate —
  over a fixed-identity stack, and the digests hash the generated files exactly as BeamCraft
  writes them: LF line endings on all platforms, with one final LF. The digest mode, the
  recorded table and the open legs live in the design note.

- **C05 offline-client acceptance uses 250 operations per client.** Each client
  authors distinct operations and may save them in batches. After publishing both
  clients' changes through rebase, verify the same final USD stage with pinned
  OpenUSD and Omniverse. This supersedes the previous 1,000-per-client scale for
  [#504](https://github.com/Apibim-com/BeamCraft/issues/504).

## 2026-11-21

- **Paginate level and assembly listings as summaries.** With `--offset` or `--limit`,
  `levels` returns `element_count` for each level and `assemblies` returns `part_count`
  for each assembly. Summary pages follow the existing listing convention of element ID
  order, `page_size` and `next_offset`.
  A single level's `elements[]` or assembly's `parts[]` can exceed the 1 MiB reply budget.
  Use `--id UUID` to read those member IDs for one level or assembly, with `--offset`
  and `--limit` paging the IDs within that record. Both kinds of pages fit the reply
  budget. Calls without pagination options keep the existing full response format and
  reply budget. [Format decision in #879](https://github.com/Apibim-com/BeamCraft/issues/879).

- **Keep external files outside model revisions (U23).** Users can keep received IFC files,
  issued reports and assignment packages in a folder such as `Attachments/` inside the project
  directory. Users manage these files directly. BeamCraft revisions carry no version or retention
  guarantee for those files. U23 is retired (#229). This
  decision supersedes the proposed manifest extension in the
  [F12 external reference workflow](../contracts/f12-external-reference-workflow-v0.1.md#5-required-acceptance-cases-and-implementation-gates).

## 2026-11-16

- **The Russia parallel-flange packs stay declared GOST 26020-83.** The GOST edition question
  of the Russia-pack findings (#628 comment 6879292471) is resolved by delegation through the
  documentation and the shipped packs (#646): the `russia` Б/Ш/К libraries (81 entries, #633,
  #667) carry `steel:profile:standard = "GOST 26020-83"` — the edition whose public tables the
  rows were re-entered and verified against — and nothing in them changes. What the newer
  editions change for the shipped shapes: GOST R 57837-2017 (introduced 2018; Rosstandart
  cancelled GOST 26020-83 for RF use on 2018-11-30) extends the assortment (К rows such as
  30К4/35К4 and the 50К series, 80Ш1–100Ш5, the С series) and republishes shared designations
  with different geometry — 30B1 is 40.80 cm² there against 26020-83's 41.92 cm² — so a
  designation alone is not unique across editions. The chain moved once more since the pack
  research: GOST 35087-2024, the interstate standard in force in RF since 2024-12-01
  (Rosstandart order 915-ст of 2024-07-11), carries the same extended assortment (including the
  У series of inclined-flange beams) and is industry-recorded as the successor of
  GOST R 57837-2017. The shipped edition therefore stays GOST 26020-83, declared on every
  entry: the declared standard per entry is what disambiguates a designation, and the market
  rolling both editions makes the declared edition a provenance statement, not a normative
  claim. A pack of the 57837-2017/35087-2024 generation remains a separate owner decision,
  taken under the standing pack discipline — its own PR naming the standard, edition and
  verification sources; it never edits the existing rows in place.

- **The inclined-flange GOST 8239/8240 series ride the kernel `tapered_i` and `tapered_c`
  families.** The second delegated question of #628/#646: the shipped pack (#688) expresses
  the GOST 8239-89 I beams through `tapered_i` and the GOST 8240-89 slope-series channels
  through `tapered_c` — the inclined-flange families of #676 — not `custom` outlines or a new
  family. The reasoning: the flange slope is data per row (`steel:profile:k`, rise over run),
  so one family serves GB/T 706 (1:6 / 1:10 exactly), GOST 8239/8240 (roll-pass ranges
  6–12 % / 4–10 %, shipped at the range middles — the standards print no per-row slope) and the
  EN 10365 UPN channels (#703, k = 0.08 / 0.05); `t` is the mean flange thickness at the middle
  of the leg, the convention both GOST standards dimension and the family's own parameter (a
  root-measured thickness converts pack-side, as UPN did); and the exact closed-form area
  degrades to the parallel-flange families at k = 0. The successor standard keeps the same
  conventions: the type У rows of GOST 35087-2024 also dimension t as the mean flange
  thickness.

## 2026-11-14

- **Undo works in a project, not only in a personal workspace.** Owner decision: as in Tekla
  Structures, Ctrl+Z / Ctrl+Y (and Ctrl+Shift+Z) undo and redo in a project opened directly
  from the start page. A project store keeps its own undo history beside it (`undo-revision`,
  `redo-revision`), with the same rule as a workspace draft: one command is one undo unit and
  each step commits a new revision with the restored layers. A personal workspace keeps
  `undo-workspace`.
- **Tekla-style navigation.** The view orbits about a rotation point: the selected element's
  centre while one is selected, else the point set with Ctrl+Shift+middle click or V, shown in
  the view; Ctrl+arrows turn 15 degrees, Shift+arrows 5, F8 locks rotation.

## 2026-11-10

- **D08 closes with CUPS-only printer submission.** Owner decision ("закрыть с границами"):
  the printer half of D08 is the native print service submission (CUPS `lp`), which covers
  macOS and Linux desktops; a platform without a submission backend refuses
  `BACKEND_UNAVAILABLE` until one exists, so the Windows submission backend and a native
  print dialog are documented follow-ups (the Windows page itself is already the exact
  1:1 PDF). The same decision moves the broader-drawing follow-up #333 out of the M4
  milestone, so the epic #464 stays open while that work is tracked.
- **Gate K8 is passed.** Owner decision: the drawings scope (D01 to D08) is accepted as
  delivered — the associative document lifecycle and publication, placed and derived views,
  sheets, annotations bound to FeatureIds, drafting tools and the PDF page, with the printer
  submission through the native print service closing D08. The Windows submission backend and
  a native print dialog stay documented follow-ups, and the native drawing UI stays tracked
  by the broader-drawing follow-up outside the M4 milestone
  ([the K8 evidence](k8-acceptance-evidence.md)).

## 2026-11-09

- **Gates K10 and K11 are passed.** Owner decision: the tools-and-views scope (T01 to T04,
  V11 to V17) and the attributes-and-schedules work (I04, I05) are accepted as delivered,
  with [the K10 and K11 evidence](k10-k11-acceptance-evidence.md) recording what was delivered
  and the follow-ups that stay documented and unscheduled. The M3 milestone closes on the same
  decision.

## 2026-11-08

- **O-G5, the magnetic grid mode (T01.8), is answered.** The owner delegated the resolution
  ("делай O-G5", 2026-11-08); the answers below go with the T01.8 delivery. The magnetic switch
  is the element's own explicit grid binding, not a session flag: `bind-grid` binds a placed
  member (plates follow in a later slice) to a local grid, `unbind-grid` releases it, and
  "magnetic on" means bound. A bound element stores its geometry in the grid's local frame and
  its world geometry is derived at read time, so a shared-grid edit writes only the grid and
  never rewrites a section element outside its scope. Deleting a grid with followers refuses
  with `GRID_IN_USE`; a shape rewrite of a bound element refuses `GRID_IN_USE` until the
  binding is released, and the release materializes the current world geometry — no implicit
  detach, so the local record and the world snapshot never diverge silently; a pinned foreign
  grid is never followed (`FOREIGN_READ_ONLY`). Following is on the grid frame — origin and
  rotation —
  not on individual lines; line-level following and automatic session-wide modes stay post-MVP.
  The T01 contract section 7.5 and the acceptance cases GR-P17 and GR-N20 to GR-N23 carry the
  delivered semantics.

## 2026-11-07

- **Every delivered issue closes through a closing reference.** Owner decision: an issue is
  closed by a merged pull request whose body carries the closing reference (`Closes #N`,
  `Fixes #N` or `Resolves #N`), never by a bare manual close, so the issue and its delivery
  record stay linked. Delta-wave and batch pull requests carry one closing reference per card
  their content delivers; work already merged without one is closed by a small docs bookkeeping
  pull request that carries the references instead.

## 2026-11-06

- **Windows coverage stays out of the pull-request route.** Fork-owner decision on
  [#500 item 4](https://github.com/axisrow/BeamCraft/issues/500#issuecomment-6676698300)
  (upstream [Apibim-com#769](https://github.com/Apibim-com/BeamCraft/issues/769) item 4):
  Windows tests are not added to pull requests. The pull-request wall keeps the recorded
  local receipt and the quality lanes; complete-workspace tests on all three operating
  systems stay in `ci-platform.yml` on integration pushes, the nightly and manual
  dispatch. The owner's Windows concern was addressed at the infrastructure level
  instead: the platform-track windows jobs are pinned to the stable `windows-2022` image
  ([#521](https://github.com/axisrow/BeamCraft/issues/521)) after the `windows-2025-vs2026`
  startup failure behind `windows-latest`, mirroring the `macos-15` pin (#517). A pull
  request that touches Windows-specific code can still be checked by hand with
  `workflow_dispatch` on its branch.
- **Curved-plate questions 6a–6c follow the project documentation and existing code
  precedent.** Fork-owner decision on [#500](https://github.com/axisrow/BeamCraft/issues/500#issuecomment-6676698300)
  (upstream [Apibim-com#769](https://github.com/Apibim-com/BeamCraft/issues/769)):
  - **6a — features on bent plates go through the developed blank.** Holes, cuts and
    corner treatments on bent plates are applied to the authored developed 2D contour,
    and the bent body is then rebuilt — the A10 design path; no booleans on curved
    bodies.
  - **6b — the IFC export stays faceted.** Exact curved-surface export
    (`IfcAdvancedBrep`) is not required; the faceted export remains. Fact recorded with
    the decision: the shipped writer emits the faceted body as
    `IfcTriangulatedFaceSet` (the `IfcFacetedBrep` wording of the upstream item does
    not match the shipped writer).
  - **6c — snapping and welding keep facets with the carried metadata.** They read the
    certified facets together with the analytic metadata already carried alongside the
    mesh (bend records, loft contours); no exact-surface machinery is built.
- **A B-Rep kernel stays out of scope.** Fork-owner decision on
  [#500 item 6d](https://github.com/axisrow/BeamCraft/issues/500#issuecomment-6676698300)
  (upstream [Apibim-com#769](https://github.com/Apibim-com/BeamCraft/issues/769) item 6d):
  a full B-Rep dependency (OpenCascade bindings, Truck or own) is not planned; the option
  stays visible in the backlog
  ([#522](https://github.com/axisrow/BeamCraft/issues/522)) and revisits only when
  arbitrary booleans on curved bodies become a requirement. This upholds the 2026-10-15
  kernel decision and the 2026-10-21 faceted-geometry decision.

  These are the fork owner's decisions, recorded for the fork. The upstream mirror
  ([Apibim-com#769](https://github.com/Apibim-com/BeamCraft/issues/769)) stays open: for
  upstream, items 4 and 6 close with the upstream maintainer's recorded decision, and it
  has not been made yet.

## 2026-11-05

- **CI wall time: quality lanes on pull requests, complete-workspace tests in a parallel
  platform track.** The owner approved the CI wall-time amendments to the
  [test-gate policy](test-gate.md) and the [CI convergence record](ci-convergence.md)
  (fork issue for the owner decision: [Apibim-com#239](https://github.com/Apibim-com/BeamCraft/issues/239)).
  `ci.yml` stays the receipt-gated aggregate of every pull request, push and dispatch:
  planning validates a current local report, the two selected operating systems run the
  compile-and-lint quality lanes, and `CI verdict` remains the single required check.
  Complete-workspace test execution moves to `ci-platform.yml` beside the canonical file,
  on every integration push, nightly and manual dispatch, on all three operating systems
  with the same budgets and evidence. Per-PR cross-OS test execution is intentionally
  moved from the CI wall to that track; the PR's test evidence is the local receipt on
  its recorded OS. Every partition of a platform's canonical shard count must run: the
  platform track also restores the macOS sixth partition that the old wall's five-shard
  tuning silently dropped. The canonical-file change ships upstream in the next wave so
  the convergence contract holds. This entry authorizes the implementation; the policy
  takes effect with its implementation PR.

## 2026-11-04

- **Syncs land by direct push to the fork's `master`; upstream receives one batch PR.** Owner
  decision: an upstream-sync merge commit lands on `master` as a direct push, never as a fork
  pull request, through the recorded gate's no-PR flow (`check --scope full --staged-merge`,
  `sync-trailer` before commit, `verify-sync` before push; the receipt binds the merge tree and
  both merge parents). The upstream repository receives the accumulated fork delta as one batch
  PR per sync wave, as with #734 and #830. Fork pull requests remain the path for regular
  feature, fix and docs work; a sync PR like #466 is not opened again.

## 2026-10-31

- **Recorded local gate and two other CI platforms.** The owner approved the
  [test-gate policy](test-gate.md), superseding the literal-Cargo rule from fork PR #346
  and the earlier Windows-on-master-only policy. One runner performs nextest plus mandatory
  doctests, records the exact tested source and enforces runtime budgets. Independent CLI
  changes may use a CLI-only local gate with an explicit UI-independence explanation; CI still
  tests the whole workspace on the other two operating systems. A missing, failed or stale
  local report fails CI, including after integration. Upstream sync retains its no-PR flow
  through a full-gate report bound to the merge tree. Release packaging is unchanged.
  This entry authorizes the implementation; the policy takes effect with its implementation
  PR, and existing PRs then need fresh local reports.

- **One full test gate, literal `cargo test --workspace`.** Owner decision on
  [issue #342](https://github.com/axisrow/BeamCraft/issues/342), after the worker survey recorded
  there (related upstream thread:
  [Apibim-com/BeamCraft#767](https://github.com/Apibim-com/BeamCraft/issues/767)). Before a pull
  request is opened or updated, the gate runs once, whole, and its result is read from that run:
  `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings`;
  `cargo test --workspace`; `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`. The test
  step is the literal `cargo test --workspace`: nextest never runs doctests, so a nextest run is
  the iteration tool (targeted `-p <crate>` runs; workspace sweeps with `--no-fail-fast`), not
  the gate, and the earlier "matching CI" wording is corrected in `CLAUDE.md` and
  `docs/development.md`. Results are read from the run itself — redirected to a file when the
  log matters, never through a pipe (`| tail` masks the exit code). While the gate runs, no
  parallel heavy builds share the machine: the e2e test
  `reference::a_reply_lists_a_bounded_number_of_foreign_prims_however_many_the_source_has`
  deadline-cancels under parallel load and passes in isolation. `docs/development.md` records
  the gate, the load rule, the test pyramid and the
  acceptance-first rule.

- **`ROADMAP.md` lists no tasks.** Owner decision: it keeps the stage, the acceptance-gate
  verdicts and the MVP scope with its deferrals, and drops the "Next work" list and the per-gate
  task status, which duplicated the issues and drifted from them
  ([#738](https://github.com/Apibim-com/BeamCraft/issues/738)). What to work on, its order and
  its state are read from the issues, milestones and the GitHub Project. An agent that starts work
  on an issue adds the label `in progress` to it (`AGENTS.md` §7).
- **Interactive-assist commands leave the CLI.** Owner decision: an agent builds a model by giving
  coordinates and ids directly, so the CLI does not need cursor picking, snapping or the start
  screen. `pick`, `snap`, `show-settings`, `set-settings`, `list-environment`,
  `suggest-project-name`, `list-recent` and `add-recent` are removed; the engine APIs stay for the
  window. This narrows the headless-first rule in `AGENTS.md` §3 to features an agent or script
  needs. `list-feature`, `lookup-feature`, `element-edges` and `work-plane` stay because
  `preview-drawing` takes a feature id. Tracked in [#753](https://github.com/Apibim-com/BeamCraft/issues/753).

## 2026-10-30

- **Material density may be zero.** Owner decision: a density of exactly zero is admitted, a
  negative one is not. A zero density gives a `current` mass of zero, which is all a massless
  auxiliary part needs (`Steel_Undefined`); no other rule for such parts is set now. Recorded in
  [the density amendment](../contracts/f04-material-density-amendment-v0.1.md).
- **Profile lookup order is model, project, environment.** A profile name is resolved first among
  the definitions of the model, then in the libraries of the project, then in the environment the
  project was created with. The model carries a copy of the environment; libraries inside the
  project folder are not implemented yet.
- **The window must create and change profiles.** Creating a profile and changing the profile of
  a placed member are required in the native window (V05/V06); neither exists yet.
- **Typed designations and parametric profile templates** (for example `50*50`, `I 300*150*7*10`)
  are wanted but not scheduled. Real regional catalogues wait for admitted sources.

## 2026-10-27

- **Task tracking moves to GitHub.** The code owner directed removal of the repository task table
  and creation of the migration PR. [GitHub issues](https://github.com/Apibim-com/BeamCraft/issues/474)
  hold task scope, dependencies, acceptance, status and evidence; milestones group delivery work.
  `ROADMAP.md` remains the stage, MVP scope and acceptance-gate overview. Contracts, design notes
  and dated owner decisions stay in the repository. Update authorized task cards directly in
  GitHub; repository scope, contract and gate-verdict changes still use docs-only PRs. Preserve
  task IDs and acceptance boundaries. The [historical table](https://github.com/Apibim-com/BeamCraft/issues/473)
  is an archive. Migration does not pass gates or reopen delivered slices.

Owner answers to [issue #129](https://github.com/Apibim-com/BeamCraft/issues/129):

- **Windows releases are built and signed locally by the owner.** A local signing capability is
  available. The owner will build and release Windows x64 and ARM64 versions on their own
  computer, signing them with the company's signing identity. This is the release policy;
  it does not claim that ARM64 packaging or signing automation is already implemented.
- **Apple developer registration and distribution signing are after the MVP.** No Apple developer
  setup is currently available. Developer registration, the paid membership, Developer ID signing
  and notarization are deferred to M6 - PostMVP. Native macOS packaging remains in the MVP;
  this decision does not remove the existing ad-hoc package signing.
- **Both IFC input workflows are in the MVP.** IFC files can be loaded as read-only reference
  models so users can author their own discipline/section against them. Separately, steel IFC
  models can be imported through BeamCraft's engineering kernel into a working, editable project,
  including the use case of creating steel detailing (KMD) from steel design (KM).
  Reference loading never makes the reference editable. Native steel import is a separate entry
  point, not the deferred I01-I03 mesh-item workflow. This supersedes the earlier blanket deferral
  of these two IFC input workflows. It does not bring IFC export into the MVP or approve the
  broader persistent R06 `builtFrom`/source-change workflow. Supported IFC subsets, mapping,
  kernel admission, refusal behavior and end-to-end acceptance still need an import contract;
  approving scope is not a claim of implementation or acceptance.
- **DSTV NC export remains after the MVP**, in M6 - PostMVP.
- **Regional profile and material catalogue coverage:** Australia, Europe, Brazil, Canada, China,
  Russia, India, Middle East, Philippines, South Africa, South America and USA. Brazil and South
  America are both retained as requested. Exact standards/editions, families and data sources
  must be specified per regional pack. The existing asset policy remains binding: every shipped
  value needs admitted provenance, a provable permitted licence and attribution. Naming a region
  does not admit any catalogue or commercial-product data.
- **The open-source/commercial question is resolved for the MVP.** The existing decision stands:
  BeamCraft's own code stays MPL-2.0 through the MVP; any later split is considered after it.
- **Acceptance gates are separate from issue #129.** That issue records owner decisions only.
  Gate verdicts require their own evidence and owner acceptance; this entry changes none of them.

## 2026-10-26

- **T01 MVP defaults.** The user delegated the unanswered grid defaults to project best practices and
  current conventions. The proposed contract amendment resolves the 2026-10-23 questions for
  T01.1 to T01.7:
  - Explicit label lists accept Cyrillic and other permitted Unicode labels; automatic schemes are
    numeric and Latin alpha only.
  - A regular-family line drag rewrites the expression and matches lines by label to retain
    AxisIds. Family mode is selected at grid creation and cannot change in the MVP.
  - U lines run parallel to local Y, V lines parallel to local X, and the Z rotation moves the full
    grid frame. Default spans reach 2000 mm beyond the other family's coordinate range, including
    endpoint projections for drawn lines.
  - The intersection syntax is `GRID:LABEL,LABEL`; placement height is level elevation plus offset
    or explicit `--z`.
  - Other USD viewers receive 50 mm diameter guide tubes at `z = 0` in derived geometry. Labels
    remain native UI text.
  - Radial grids remain after the MVP with curves. Magnetic mode remains deferred until its
    ownership and scope dependencies are resolved.
  - Exact T01.1 to T01.7 acceptance is in the [T01 contract](../contracts/t01-project-grids-draft-v0.1.md);
    magnetic mode and curved grids stay separate slices.

## 2026-10-24

- **Windows CI runs on merge to master only.** Owner decision on
  [issue #180](https://github.com/Apibim-com/BeamCraft/issues/180): the Windows legs of CI (the
  Windows quality job and the Windows test archive with its shards) run on pushes to `master` and
  on manual runs, not on pull requests. This reduces demand instead of buying capacity: pull
  request bursts no longer queue for the account's scarce Windows runners. Linux and macOS still
  gate every pull request. A Windows-only failure is found after the merge and fixed in a
  follow-up; a pull request that touches Windows-specific code can run the full matrix by hand
  with `workflow_dispatch` on its branch.
- **Gates K1 and K2 are passed.** Owner decision on [issue #125](https://github.com/Apibim-com/BeamCraft/issues/125):
  the per-gate verdicts of [the K1 and K2 evidence](k1-k2-acceptance-evidence.md) are accepted
  together with the fixes merged since (#174 for the K1 plate contours, #222 for rigid member
  placement and the negative-width code). The limits still listed there are accepted, not
  waived as passes: a rotated plate placement (F06-POS-11) stays `UNSUPPORTED_GEOMETRY`, the
  face-table strings carry the `plate:f.` prefix, and the F04 envelope, workspace and
  trusted-context cases stay unrun until a decoder and a trusted context exist. The sign-off of
  K3 to K5 was still open at that date. Update 2026-10-27: gate acceptance is tracked separately
  from [issue #129](https://github.com/Apibim-com/BeamCraft/issues/129); this changes no verdict.

## 2026-10-23

- **Development starts with grids.** Owner decision ([issue #192](https://github.com/Apibim-com/BeamCraft/issues/192)):
  grids (axes) are the first work item, ahead of the milestones M1 to M5 of 2026-10-21, which
  become M0 (grids) followed by M1 to M5. The contract is written first, as a draft for review:
  [project grids](../contracts/t01-project-grids-draft-v0.1.md), with task T01 split into the
  slices T01.1 to T01.9. The owner's answers of the same day:
  - A grid is two families, U and V, of named lines (GridLines), as in the IFC schema (`IfcGrid`,
    `IfcGridAxis`). Each line has a name such as `A`, `1` or `Г-1`; the character `/` is allowed in
    a name. In the MVP a line is straight; arcs and curves, and with them radial grids, come after
    the MVP.
  - A regular family is typed as an expression, `0 5*6000` (first position, then distances, `N*D` for
    `N` equal distances); the expression is kept so a step is edited fast. Lines can also be drawn
    one by one. Names are a list of words separated by spaces; no letters are skipped.
  - Lines are records inside one grid element, with stable ids. A point on an intersection is one
    parameter in a command. Grid names need not be unique.
  - The height of a placed element is a level plus an offset. A section project uses a grid of the
    pinned coordination project, read-only, so a grid is not created again for every section.
  - Limits: 64 grids per project, 200 lines per family.
  - Grids are visible to other USD viewers as thin tubes (details open). A **magnetic** mode, in
    which placed elements follow a grid, is wanted (details open).
  - Open questions at the time were listed in section 12 of the contract (O-G5, O-G7, O-G11 to
    O-G16). The 2026-10-26 defaults below resolve the MVP questions except magnetic mode O-G5.
  - Grids and levels share one shared scope; an ordinary section edit changes neither. No export
    (IFC, BOM, numbering) carries grids in the MVP.

- **Plate position, corners and contour editing.** Owner decisions, written up as a draft in
  [the plate amendment](../contracts/f04-plate-amendment-draft-v0.1.md) for review:
  - A plate has a thickness side `top`, `middle` or `bottom` from its contour plane: `top` lays the
    thickness off in `+Z`, `bottom` in `-Z`, `middle` half each way. The default `top` keeps every
    existing plate unchanged.
  - A contour vertex may carry a chamfer or a rounding. A chamfer takes two distances, one along
    the previous edge and one along the next, or one distance for a symmetric cut. A rounding takes
    only a radius. A rounded corner is a stored radius, not a stored polygon; its mesh is faceted
    to a stated chord deviation.
  - A plate contour is edited in its plane: drag a vertex, drag an edge, insert a vertex in the
    middle of an edge, delete a vertex. A plate never drops below three vertices; delete is
    refused on a triangle.
  - Numbering follows the geometry: plates that differ only in the thickness side are one group
    (O-2 decided). Contour vertices stay addressed by position, with no stable ids for now (O-1
    decided).
  - Process: a reference screenshot of another product stays a private observation outside the
    repository (`AGENTS.md` §1.1); only the behaviour, described in our own words, is recorded.
- **Bolt geometry, fastener library and generated holes.** Owner decisions, written up as a
  draft in [the bolt amendment](../contracts/f04-bolt-fastener-amendment-draft-v0.1.md) for review:
  - A bolt group places a real fastener (head, shank, nut, washers as geometry). Its sizes come
    from a definition in a fastener library: the user picks the standard and size, and the washer
    under the head and under the nut are switches. The definition is pinned into the project, so
    changing the library changes no existing group.
  - A group is defined by two points (the line it follows), a reference plane with a rotation,
    an offset on the plane and a depth (these position values give the shank axis; there is no
    separate axis input), offsets, and spacings or a count and a pitch; one edit command changes
    any of them. One group is one row; a rectangular arrangement is several groups.
  - A setting says whether the group generates holes in the connected parts (bolts) or none
    (screws and other fasteners that need no hole). Hole types beyond the round through hole
    (oversize, slots, different holes per part, blind holes) come after the MVP.
  - Holes in beams (web, flange, hollow-section walls) get their own contract, written up in
    [the member hole amendment](../contracts/f06-member-hole-amendment-draft-v0.1.md) (tasks G14.1,
    G14.2, A04.2): bolted beam connections need them.
  - Environments are not built for now; the first fastener library holds one European DIN set.
    Values enter only with a recorded source and licence (`AGENTS.md` §1.2); the repository also
    ships a synthetic example library.
  - Open: which DIN or ISO numbers make the first set and who enters the values (O-B2a).
- **A workshop weld builds an assembly.** Owner decision, written up as a draft in
  [the weld assembly amendment](../contracts/f04-weld-assembly-amendment-draft-v0.1.md): a weld
  made in the workshop joins its two parts into one assembly automatically. The first part named is
  the main part and the second is attached to it. A site weld changes no assembly. A part in
  another assembly is a conflict for now, not a silent move (open O-W1: nest the whole
  sub-assembly instead).

## 2026-10-22

- **Point 5 deferred for a decision after the MVP.** Revisit the KM-to-KMD `builtFrom`
  workflow and broader inter-section source dependencies after the MVP; do not implement or
  finalize that design now. R06 is deferred, and the earlier KM-to-KMD description is a candidate
  direction to reassess, not committed MVP scope. Approved opening assignments (stage 4), common
  viewing (stage 6), exact reference pins and IFC conversion provenance remain in the current
  contract package. Deferring point 5 does not remove their required version/evidence tracking.
- **Section projects and reproducible coordination: foundation approved.** Distinguish an
  engineering module (`steel`) from a responsible project section (`KM`, `KMD`) and its optional
  zones. Sections can share one project store or publish independent projects under one common
  standard. A coordination revision pins the exact source revisions; a new section publication
  does not update coordination automatically. This extends the project-organization decision of
  2026-10-20 from independent zone projects to independent section projects as well. The draft
  specifications are [F12](../contracts/f12-project-coordination-v0.1.md) and its
  [F10 0.2 amendment](../contracts/f10-domain-vocabulary-v0.2.md). Their detailed clauses are for
  review; approved direction is not a claim of implementation or frozen contract acceptance.
- **One opening assignment.** The initiating engineer creates one shared assignment for an
  opening; the responsible host-section engineer decides whether it is acceptable. The physical
  opening is separately authored in the host model and linked to the assignment. Acceptance is
  distinct from implementation, and applies to the reviewed request/host versions. The reserved
  F10 mechanism is not an implemented workflow.
- **Stage 4 approved: reference-first design and assignment files.** Services engineers take a
  pinned structural project as a read-only reference and model pipes/ducts without cutting holes.
  They collect required openings and send a file containing individual assignments; structural
  engineers decide per item and author accepted openings in their own model. Decisions and
  implementation evidence return in a response file. Retransmission creates no duplicates.
  Acceptance of a 150 mm proposal never approves its 200 mm successor and never overwrites it;
  retain the old decision with the exact proposal/host versions it reviewed. A changed structural
  basis likewise requires revalidation. The [F12 stage 4 companion](../contracts/f12-opening-assignments-v0.1.md)
  specifies this workflow in the same branch and PR. Detailed encoding and executable acceptance
  remain open; this approval adds neither a general project-review system nor runtime features.
- **Stage 6 approved: common Craft viewing, specialized editing.** Every Craft application
  can inspect admitted project content from other sections. Editing requires the compatible
  owning engineering module, for example MEP capabilities in MEPCraft, plus authority over
  the active section/zone. Application names and viewing capability grant no editing rights.
  An unavailable module leaves its content preserved and read-only. Supplied display geometry
  does not establish engineering validity; unsupported representations remain explicitly
  unavailable. The [F12 stage 6 companion](../contracts/f12-craft-read-capabilities-v0.1.md)
  belongs in the same branch and PR. This is a contract direction, not a claim that MEPCraft
  or additional engineering modules have been implemented.
- **One workflow across company arrangements.** The same section-based workflow must work
  when a company authors all sections, authors only one and receives all other models as IFC,
  or authors several and receives the rest as references. Native authoring versus foreign
  referencing is a per-model distinction, not a project-wide operating mode. Module/scope
  permissions and exact-version assignment decisions are the same in all arrangements;
  internal exchange and external reports are delivery choices. F12 PC-WORK-001 requires all
  three scenarios in acceptance, independently of single-store or multi-project organization.
- **Single-section companies and external IFC references.** A company can author only KM or
  OV in Craft while receiving the other disciplines as IFC. One IFC delivery becomes one logical
  read-only USD reference with retained original bytes, conversion provenance, source identifiers,
  units/frame mapping and an explicit loss report. It never becomes editable native elements
  merely through conversion. Another Craft project or a shared coordination project is not a
  prerequisite. Opening assignments can be issued as human-readable reports to external engineers,
  with external replies explicitly recorded against exact proposal/source versions; no Craft
  application, account or machine-readable response is required from the recipient. The
  [F12 external-reference companion](../contracts/f12-external-reference-workflow-v0.1.md)
  specifies this extension in the same PR. This selects the reference-conversion boundary for
  E04; its supported IFC subset, converter and implementation remain to be specified. I01–I03
  editable-item work remains deferred and unchanged.
- **Existing foundations retained.** USD remains the model; source element identity, immutable
  revisions, typed commands and operation-based merge remain authoritative. The frozen F04/F06/
  F10 0.1 documents and their existing schemas stay unchanged. C03–C06 remain after the MVP;
  approval/review tooling, remote hosting and additional engineering modules are not added to
  the current implementation scope.

## 2026-10-21

- **MVP scope widened.** The first version is a full manual steel-modelling tool with views,
  display control, attributes and drawings, not only a frame with a bill of materials. Still
  a free single-user desktop product, still no automation: no parametric connections, macros or
  automatic detailing. The scope of 2026-10-18 and 2026-10-20 is replaced by the list below.
  1. **Modelling:** columns, beams, polybeams, curved beams, plates, bent plates, lofted plates and
     other plates of complex contour; fits, cuts, chamfers, split and combine; the full section
     placement (plane, depth, rotation, offsets); part classes.
  2. **Connection objects and assemblies:** bolt groups with holes in all connected parts, welds,
     assemblies, nested assemblies, explode an assembly, numbering.
  3. **Attributes and schedules:** user-defined attributes on any element; schedules built from
     them. Items (elements with foreign or own mesh geometry) are after the MVP (see below).
  4. **Model tools:** copy, move, rotate, mirror, arrays; grids; construction points, lines and
     circles; numeric input and direction lock.
  5. **Views and display:** named 3D and plane views, filters, cut plane, five render modes on
     Ctrl+1 to Ctrl+5, colour by filter or class (saved representation sets and a temporary
     overlay that never changes the model), the bottom bar of selection switches, the snap panel,
     the orthographic and perspective switch.
  6. **Drawings and drafting, all manual:** the user places views on a sheet; a drawing view shows
     what the chosen model view and its filters show (a view of the columns shows the columns).
     Dimensions, marks and leaders are placed by hand; the view title is configurable. Dimensions
     and marks stay bound to model features. No automatic views, dimensioning or mark placement.
     Drafting tools, PDF and print.
  Order of work (milestones, each its own set of PRs): M1 modelling and the UI shell (selection
  bar, snap panel, projection switch, render modes); M2 model tools, views, filters, cut plane,
  colour by filter, classes; M3 attributes and schedules; M4 drawings; M5 the alpha scenario
  and packaging over the whole scope (Q01, Q02). Gates K9 to K11 are added; K8 (drawings) is no
  longer deferred. The task cards are now indexed in the [GitHub catalogue](https://github.com/Apibim-com/BeamCraft/issues/474).
- **Still after the MVP:** items (I01 to I03: the item contract and reading GLB and IFC geometry), IFC export (E01, E02), multi-client rebase and conflicts (C03–C06),
  reference measurements (R02–R03), DSTV NC and DXF output, parametric connections and macros,
  concrete and reinforcement, analysis.
- **Items after the MVP.** Items (I01), and with them reading GLB (I02) and IFC geometry (I03),
  are deferred whole. When they come back, only the geometry of a product becomes an item, no IFC
  model is converted into native elements, and files are untrusted input (`AGENTS.md` §4).
  The item contract is [I01](../contracts/i01-item-contract-v0.1.md) (owner decisions of 2026-12-11).
- **We compute only our own quantities.** Mass and volume that BeamCraft does not compute itself
  (items, foreign references, any other element) are entered by the user as `bim:userMassKg` and
  `bim:userVolumeMm3`, shown in their own schedule columns and never merged with computed values
  (2026-12-11). No backward compatibility is kept for contract edits: contracts change in place.
- **Own palette and shortcuts data.** The class colour palette, render-mode set and shortcut
  map are our own design and user-remappable presets (environment data). The Ctrl+1 to Ctrl+5
  habit is kept as a usability choice; no colour table, label or text of another product is
  copied (`AGENTS.md` §1–2). The owner's private functional notes stay outside the repository.
- **Explode means dissolve.** Exploding an assembly deletes the assembly and leaves its parts as
  loose, unlinked elements; geometry, placement and attributes of the parts do not change. It is not
  a display-only exploded view. Exploding acts on one level: the sub-assemblies of an exploded
  assembly stay assemblies. It is undoable; numbering becomes stale.
- **Curved geometry stays faceted.** Bent, lofted and curved parts are meshes built to a stated
  chord deviation, like holes (amendment A-2, D-2); no analytical curved-surface kernel for the
  MVP. The deviation is reported with the result.

### Defaults fixed for this scope

- Plates: only the kinds listed above (contours with arcs, chamfers and rounded corners, bent and
  lofted plates); nothing further in the MVP.
- Drawing views default to scale 1:100; the scale is a property of each view and can be changed.
  Further sheet defaults (sizes, title-block fields) are settled in task D05 and are presets the
  user can change.

## 2026-10-20

- **K0 passed.** Every foundation task is done or retired by decision: F04, F06 and F10 frozen at
  0.1.0, F08 a living document checked by CI, F01, F07 and F11 done, F03, F05 and F09 retired, and
  the F02 requirements map kept outside the repository.
- **IFC export after the MVP.** IFC needs independent validation and has many details of its own;
  the MVP takes the model out as a bill of materials, and the model itself is ordinary USD. The E01
  contract stays a draft and the experimental `export-ifc` stays in the code; their acceptance moves
  after the MVP.
- **Project organization.** Layers are split by discipline and optional zone, named
  `<code>[_<zone>]_<discipline>.usda` with the discipline codes `Coord`, `Grids`, `KM`, `KMD`, `KR`, `AR`,
  `AI`, `GP`, `EOM`, `VK`, `OV`, `SS`, `TH`, each present only when the project has that discipline;
  no program version in names. The coordination layer is
  the root and carries the project code, name, organization and zones. A team may instead keep one
  project per zone and coordinate them from a project on top. Levels are elements in the `Grids`
  layer, not layers of their own. Recorded in the architecture note; tasks U19 to U21.
- **No separate USD worker process.** USD is read and written in the main process by the pure-Rust
  layer engine. The worker existed to isolate the C++ SDK, whose crashes cannot be caught; with
  `openusd` a bad file is an ordinary error, own project files are verified by SHA-256 before
  parsing, and foreign files are read under size and depth budgets. The worker binary, its host
  supervision and the F05 protocol are removed (task U17, [issue #146](https://github.com/Apibim-com/BeamCraft/issues/146)). This replaces the separate-process decision of 2026-10-16.
- **Prim naming rule** (F04 amendment A-3; [architecture](../architecture.md#prim-hierarchy-and-naming-rule)):
  paths hold only category and identity (`/World/Steel/Parts/PRT_<uuid>`, `/World/Levels/LVL_<uuid>`,
  `/World/Definitions/Profiles/PRF_<sha256>`, ...); disciplines are second-level folders; names,
  assemblies, levels and marks are attributes and relationships. Compatibility is broken on
  purpose: stores written before task U16 are not migrated while the project is pre-alpha.
- **Assemblies are relationships, not parents.** A stable path keeps every link to a part valid
  when it changes assembly, and a part belongs to several groupings at once. Splitting storage into
  more files (per assembly, zone or element) is a separate performance decision for U10/U15 and
  changes no path.
- **No clean-room process.** BeamCraft is written from scratch with its own logic and nothing is
  reverse-engineered, so the F09 process (implementer admission, exposure records, isolated kernel
  agents) is retired and its documents removed. The asset and provenance rules of `AGENTS.md` §1–2 stay:
  nothing from Tekla or Trimble, no decompiling, no copied documentation, tables or GPL code.
- **No progress log.** History is git, the pull requests and the design notes; `ROADMAP.md` keeps
  only the stage, gate verdicts and MVP scope and changes in docs-only PRs. A single log file would
  conflict in every PR. Release notes are generated from merged PRs at tag time.
- **Review threshold for contributor PRs.** A contributor PR goes back to its author only for a
  blocking problem: failing tests, a merge conflict, broken store or schema compatibility, or a
  contract violation. Wording and stale references are fixed by us in a follow-up PR.
- **A03 cuts merged as element attributes.** PR #113 (one plane cut per element, authored at
  creation, `steel:cut:*`) is merged although amendment A-2 calls for `CutByPlane` operation
  records; moving to the records is our debt under A03.
- **A09: stored numbering of PR #103** is the implementation; the competing PR #110 (manual marks
  `number-assign`, `bim:mark`) is closed. Manual mark editing may come later on top of #103.

## 2026-10-19

**F06 amendment A-2** (recorded in the [F06 contract](../contracts/f06-geometry-contract-v0.1.md) and
[`g08-f06-a2-notes.md`](../design/g08-f06-a2-notes.md)):

| # | Decision |
|---|----------|
| D-1 | The contract covers holes, plane cuts and contour extrusion with polygonal cavities; true curved surfaces are unsupported |
| D-2 | A round hole is a regular N-gon; N grows with the diameter (chord deviation ≤ 0.05 mm, at least 16, at most 256, a multiple of 4) |
| D-3 | A certified closed mesh reports the midpoint of its enclosing volume interval as `current`, with the interval width |
| D-4 | FeatureIds `extrusion` and `cut`; tokens `GEO_OP_UNSUPPORTED` and `GEO_OP_NO_EFFECT`; index addressing is forbidden |
| D-5 | No project limit on holes; the present capacity is a certification performance defect (task G10); until G10 an honest "kernel capacity exceeded" refusal, nothing published |
| D-6 | F06-NEG-39 and NEG-08 are superseded (A02.1 and A-1) |
| D-7 | A wrongly built element (for example a reversed contour) is kept as degenerate without derived data; once fixed, geometry and quantities are computed (task P-Degenerate) |

## 2026-10-18

- **A09 without C05** for the MVP: numbering approval is sequential and single-user.
- **Mass.** Mass = section area × length × density of the project material. The area comes from
  the catalogue when a profile is inserted from a library, otherwise the kernel computes it with
  the exact arc formula and the mass is marked computed (`area_source`: `catalogue` | `computed`).
  A tabulated mass per metre is a reference field only. Full values are stored; rounding happens
  only on output (0.1 kg by default). Check case: section 30B1, 6 m, 7850 kg/m³ gives 192.2 kg
  from the catalogue area (40.8 cm²) and 192.17 kg from the exact arcs. The 40.8 cm² value is the
  new-generation assortment of the designation — STO ASChM 20-93 / GOST R 57837-2017 give 30B1 as
  h 298, b 149, s 5.5, t 8, R 13, the dimensions of the P-Mass reference section these numbers
  come from; GOST 27772-2015 grades the steel, not the section. GOST 26020-83's 30B1 is
  41.92 cm² / 32.9 kg/m — the edition the shipped `russia` environment admits. Which assortment
  generation or generations BeamCraft carries is an open owner question (#628).
- **Declared versus computed area (A07 D3).** A difference above 1 percent is a warning
  (`declared_area_warning`), never a refusal: catalogues use simplified radii.
- **History compaction (U14).** Undo past the compaction boundary is impossible and shown in the
  dry-run report; an old `op_id` is no longer recognised once its journal entry is rotated (entries
  referenced by kept revisions are not rotated); the head keeps its UUID and number; a real
  compaction needs `--backup DIR` or an explicit `--no-backup`.
- **Retention policy (proposal, not yet in code).** An undo window of the last 50 operations,
  configurable; milestones kept by compaction (manual, and automatic before numbering approval,
  IFC/BOM export and publication); no eternal history by default; U15 planned next to U14.

## 2026-10-17

- **USD features adopted from studying a public Omniverse sample** (observation only; the sample's
  bytes, names, geometry and materials never enter the repository): `UsdPreviewSurface` appearance
  with `displayColor` fallback, separate from the engineering material (U08); model `kind`,
  `displayName`, `extent` (U09); payloads for heavy geometry (U10); instancing of shared geometry
  (U11); units and axis correction on our reference wrapper, never on foreign prims (R01); saved
  views, review notes and measurements as our own objects bound to `bim:id` and revision (W01–W03);
  keeping foreign root-layer data that other tools write (W04). Not adopted: hash prim names,
  units baked into matrices, MDL-only materials, network asset paths, numbers with units in
  strings, overrides on foreign or instance-proxy prims.
- **Design options** are named delta layers over a base revision (an unpublished named changeset),
  not variantSets in the authored model. Switching is a view setting; accepting publishes the
  layer as an ordinary changeset; rejecting deletes it. Numbering, BOM, IFC and drawings use the
  accepted revision by default. VariantSets may be generated in a viewing package only (N07).
- **Discipline views** are view state (saved views), not model data. Own element representations
  use the standard `purpose` (Full `render`, Simplified `proxy`, Axis `guide`); engineering reads
  Full only.
- **Element data for schedules.** Three levels: authored inputs, immutable definitions by digest,
  derived quantities computed in the same transaction as the edit with an input signature. A BOM
  reads stored quantities from the snapshot and never recomputes them; totals are queries, not
  model data.

## 2026-10-16

- **USD layer engine: variant C** (F11): pure-Rust `openusd` 0.8.x behind a thin BeamCraft
  wrapper; the official SDK only as an explicit fallback and test oracle.
- **Desktop only** on Windows, Linux and macOS; only `geom`, `model` and `kernel` keep the WASM
  requirement.
- **Holes and cuts are our own implementation** without third-party kernels (scope widened by
  A-2 D-1). Member roll uses `f64::sin`/`cos`.

## 2026-10-15

- **Own kernel.** IFC-lite, Manifold, truck and OCCT are not production backends and are not
  copied or ported; the kernel is ours. No external math crates either: the scalar types and the
  ordered arithmetic of F06 are BeamCraft's own.
- **MSRV 1.96** (required by `openusd`).

## M5 CLI delivery decisions (2026-10-27)

The owner approved implementation of M5 with all missing engine/API and CLI dependencies
from M1 through M4, with a matrix of scenarios rather than only the five-part frame.
The current plate, fastener and member-hole amendments are accepted with their stated MVP
limits (including the 0.05 mm curve rule and the restricted generated-hole scope).
Schedule templates (I05) are shared, owned model USD entities with revisions, footprints,
commit and undo. Items/import, IFC certification, deferred collaboration, native UI/GPU
acceptance and release publication are not added to this scope. No automatic merges.
See [M5 CLI delivery](m5-cli-delivery.md) for dependencies and acceptance.

## Q03 model checks: automatic geometry versus owner decisions (2026-11-15)

For the `check-model` harness (design in issue #634, contract in
[the Q03 draft](../contracts/q03-model-checks-draft-v0.1.md)), the boundary is fixed:

- **The engine computes and reports; it does not decide or edit.** Checks recompute dependent
  requirements from recorded inputs and the current model on every run, but never change cut
  geometry. Whether cuts must follow dimension changes without an explicit modelling command
  remains a separate, still-open owner decision; parametric connections stay deferred by
  `ROADMAP.md`.
- **The product does not invent dimensions.** Only dimensions explicitly required by the owner
  are checkable inputs; the sample's 10 mm corner cut is such an input, independent of any weld
  leg, and stays 10 mm until the owner changes it. A measured value never substitutes an
  expected value.
- **No normative rule ships unverified.** The normative research (SP 16.13330.2017 15.5.2 and
  14.1.7/Table 38, EN 1993-1-8:2005 §6.2.6, AISC FAQ 8.2.4/8.3.4/8.3.6/8.3.8 over AWS D1.1
  7.21.1, AISC Design Guide 1, retrievals in the contract) justifies no universal corner-cut
  range and no automatic upper bound for this joint. `CORNER_OVERCUT` checks only against an
  explicit recorded bound; weld adequacy stays `unknown` in v0.1; the supported rule set
  contains no normative rule until a slice pins one with document, edition, clause, joint types,
  required inputs and retrieval.

## Open questions

| # | Question | Blocks |
|---|----------|--------|
| 1 | Independent IFC validation tool (E01 Q-8) | E02 acceptance |
| 2 | macOS runtime verification without project hardware; Developer ID signing/notarization is deferred after the MVP by the 2026-10-27 decision | Q02 runtime acceptance |
| 3 | IFC reference conversion and editable steel import: supported subsets, mapping, kernel admission, budgets and provenance (both input workflows in the MVP from 2026-10-27) | E04 reference-loading slice and native steel IFC import |
| 4 | Live channel and permission model (C07, C08) | C07, C08 |
| 5 | ~~Grid contract draft: owner answers to O-G5, O-G7 and O-G11 to O-G16~~ Answered: O-G7 and O-G11 to O-G16 by the 2026-10-26 defaults, O-G5 (magnetic mode) on 2026-11-08 — both recorded in the [contract](../contracts/t01-project-grids-draft-v0.1.md) sections 12 and 7.5 | — |
| 5 | Where saved views and review notes live: workspace only or a shared review layer | W01, W02 |
| 6 | Variant sets in our own layers (N07) | N07 |
| 7 | Local use of the third-party USD sample under its licence | N08 |
| 8 | Design options private or visible to everyone | O01 |
| 9 | What a rejected design option keeps besides its journal entry | O01 |
| 10 | Enabling options with overlapping footprints at once, marked as conflicting | O01 |
| 11 | Retention defaults of the history policy (window size, automatic milestones) | U14 follow-up, U15 |
| 12 | Which DIN or ISO numbers make the first fastener set and who enters the values (bolt amendment O-B2a) | A14.1 |
| 13 | Whole sub-assembly nested instead of a conflict when a workshop weld meets a part already in an assembly (weld amendment O-W1) | A06.2, A16 |
| 14 | Whether bolts and welds are numbered, and where defaults for omitted command arguments live (project, user or both) | A09 follow-up |
| 15 | Whether the South Africa pack's grades follow the 2019 revisions of EN 10025 (the series half is decided: the 2026-12-11 decision adds the locally stocked EN 10365 UB and UC series beside the IPE rows, PFC a later slice, UBP deferred, IPEAA excluded) | #714 |
