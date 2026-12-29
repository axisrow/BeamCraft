# Q03: model checks contract draft (`check-model`), version 0.1.0

Status: **draft.** This document is the slice 1 contract of [fork issue axisrow/BeamCraft#634](https://github.com/axisrow/BeamCraft/issues/634)
(delivery task [fork issue axisrow/BeamCraft#661](https://github.com/axisrow/BeamCraft/issues/661)): it defines what the
`check-model` harness checks, against what basis, with what tolerances and report semantics.
Slices 2–5 and the follow-ups of epic #634 (#721–#728, #741) implement it; every change of
behaviour changes the code and this document together, and the "Validated" and "Amended"
paragraphs of section 7.1 record what each delivery proved. The normative research of
section 3 was retrieved on 2026-11-15; unverified rules stay outside the supported set.

The guarantee is detection within the declared scope and the supported rules. These checks do
not block export or publication, and a green report is not a structural design approval. The
engine checks the evaluated model against explicit requirements and applicable rules; intent
that cannot be inferred from geometry is recorded, never remembered by an LLM or reconstructed
from a picture.

## 1. Rules

1. **Numbers come only from recorded requirements or from pinned, cited rules.** The product
   does not invent or judge dimensions the user did not give. Where a check needs a number and
   no recorded requirement or supported rule supplies one, the result is `unknown` with the
   missing inputs named.
2. **A requirement is an input, not a measurement.** A stored required value is never replaced
   by a measured one, and no requirement is silently rewritten because another input changed.
   The sample's 10 mm corner cut stays 10 mm until the owner changes it; a 10 mm cut does not
   imply a 10 mm weld.
3. **`unknown` is a status, never a pass.** Unknown mass is not shown as zero; an unknown check
   is not shown as green and blocks nothing.
4. **Every result names its basis**: the explicit requirement, the rule reference, or the
   geometric identity it rests on. A result without a basis is refused, not shipped.
5. **Final evaluated bodies only.** Checks run on the solid after all supported operations
   (corner treatments, holes, plane cuts, fits). An uncut or unholed proxy is never tested as
   if it were the finished part.
6. **Detection only.** `check-model` reports; it does not edit the model, block export or
   publication, or auto-repair geometry. Automatic changes to cut geometry are a separate,
   still-open owner decision (recorded in `docs/plan/decisions.md`).
7. **Provenance follows `AGENTS.md` section 2**: public specifications cited by document,
   edition and clause (section 3). Nothing is taken from commercial detailing software, and no
   number enters the supported set without its retrieval recorded here.

## 2. Scope of the first delivery

### 2.1 Classification of the planned checks

Each planned check is classified by what kind of basis it may consume:

- **Geometric** — decidable from the final evaluated geometry alone, with the tolerances of
  section 7. No normative content.
- **Owner constraint** — needs a requirement recorded by the owner (sections 4–5) plus
  geometric detection. Without the recorded requirement the check is *not applicable*
  (established absence of a declared requirement), not `unknown`.
- **Normative** — needs a public rule pinned by document, edition and clause in the supported
  set (section 3). Today the supported set is empty, so a check whose remaining content is
  normative stays `unknown` unless the owner recorded an explicit requirement for it.

| Code | Classification | Basis in v0.1 |
|------|----------------|---------------|
| `PART_CLASH` | geometric | penetration beyond the product contact tolerance (section 7), including full containment; no normative content |
| `PART_WITHOUT_MATERIAL` | geometric (completeness) | a part lacks a material and its mass is unknown |
| `PART_DEGENERATE` | geometric (completeness) | established degenerate geometry state, reported with its existing `geometry_reason`; unsupported geometry is not relabelled degenerate |
| `QUANTITY_STALE` | geometric (completeness) | the existing quantity assessment reports stale stored volume or mass; the existing status and cause are reused, accepted stale snapshots distinguished from integrity failures |
| `BOLT_TOO_SHORT` | geometric | the length of a placed bolt group is less than its head, washers, thickest clamped pack, nut and thread protrusion need, measured as the placement measures them (F04 bolt amendment, Length); `measured_mm` is the length the bolts have and `required_mm` the length they need; a group whose parts cannot be measured gives no finding |
| `PART_UNCONNECTED` | owner constraint + geometric | a required connection declared in joint intent is absent for an element in the declared scope; no declared scope ⇒ not applicable |
| `WELD_WITHOUT_CONTACT` | owner constraint or normative | gap at the validated local joint outside the permitted range; v0.1 checks it only against an explicit owner gap requirement — no normative permitted-gap rule is supported yet (section 3.3): a declared weld connection with neither a recorded gap requirement nor a supported rule is `unknown` (`no_supported_rule`), and with no declared connection to judge the check is `not_applicable`; unvalidated local attachment is `unknown` too |
| `CONTACT_WITHOUT_CONNECTION` | owner constraint + geometric | a contact that declared joint intent requires to be connected has no such connection; contact alone never proves a weld is needed |
| `CORNER_NOT_CUT` | owner constraint + geometric | a required corner cut is absent, undersized, or does not provide the recorded local clearance — including the dependent weld-clearance judgement of section 4.4, which rides this token; v0.1 checks existence and size only against recorded requirements — no normative existence rule for this joint is supported (section 3.2) |
| `CORNER_OVERCUT` | owner constraint | a cut exceeds the upper edge of the recorded requirement's acceptance band (section 7.3): the explicitly recorded size is itself the upper bound #634 allows, and a recorded standalone maximum tightens it; no normative upper bound exists (section 3.2); with no recorded corner-cut requirement at all the check is `not_applicable` |
| `DERIVED_MISMATCH` | owner constraint + geometric | the extent of the target's final evaluated body along a recorded world axis lies outside the recorded size widened by its recorded tolerance (section 7.3); the size is a recorded derivation — a pinned calculator rule, its inputs and what they were read from (section 15.5) — which the calculator re-derives when it is recorded and the check never recomputes; with no recorded derived requirement the check is `not_applicable`; a target that is no evaluated part of the checked revision is `unknown` (`target_unresolved`) |

A check requested but not in this table is `unknown` with reason `unsupported_rule`; it never
enters the supported set and never reports pass or fail. Unverified rules stay unknown: that is
the difference between "not checked" and "checked and fine".

### 2.2 Not in the first version

Blocking export and publication; waivers of findings; general weld-strength/design verification
and normative tables beyond the supported corner-cut rules (including normative weld leg limits
and bolt edge distances — the dependent geometric clearance check of section 4.4 is not one: it
consumes no normative table and validates no weld adequacy); a checks panel in the window;
automatic fixing or automatically changing cut geometry when related dimensions change.

## 3. Normative research: the column-base joint

The sample joint (from [fork issue axisrow/BeamCraft#559](https://github.com/axisrow/BeamCraft/issues/559), corrected by
[fork issue axisrow/BeamCraft#634](https://github.com/axisrow/BeamCraft/issues/634)): a base plate on a foundation, a column
standing on it, and vertical stiffener ribs between the column flanges. Each rib's **lower inner
corner** — where the rib meets both the column flange and the base plate — carries a corner cut
(clearance notch). The owner requested a **10 mm** cut for this example; that dimension is a user
input for this model, not a specified weld leg and not a universal normative dimension.

Three distinct requirements are easily conflated and must stay distinct in every rule: **weld
clearance** (space for the weld and its root opening at this joint), **access for welding**
(room to start, run and terminate the weld beyond an obstruction), and **other detailing
requirements** (drainage, corrosion, erection tolerance, restraint relief). A source may speak
to one of them and none of the others; a check names which one its basis addresses.

### 3.1 Sources and retrievals

Retrieved 2026-11-15. Each entry states what the source says, where it was retrieved, and its
applicability limit for this joint.

| # | Source, edition, clause | What it establishes | Retrieval | Applicability limit |
|---|--------------------------|---------------------|-----------|---------------------|
| S1 | **SP 16.13330.2017** "Стальные конструкции" (актуализированная редакция СНиП II-23-81*, amendments No. 1–3, No. 3 dated 2022-01-16), clause **15.5.2** (section 15.5 "Балки") | welded beams' transverse stiffeners **must have cutouts** («вырезы») so the continuous web-to-flange (поясные) welds can pass | [Public mirror of the specification text](https://meganorm.ru/mega_doc/norm_update_29032025/pravila/0/sp_16_13330_2017_svod_pravil_stalnye_konstruktsii.html) (the mirror cited by #634); full text confirmed via the [flamax.ru PDF](https://www.flamax.ru/upload/iblock/8e1/pgbdxh35dekyyl05vkliyx43vif7gdb7/SP_16.13330.2017_Stalnye_konstruktsii.pdf) and the [gktgs.ru PDF with amendments](https://gktgs.ru/assets/files/sp/sp-16-13330-2017-stalnye-konstrukcii-aktualizirovannaya-redakciya-snip-ii-23-81-s-popravkoj-s-izmeneniem-n-1-2.pdf) | **Scopes to welded beams** (web, flanges, transverse stiffeners): the cutout exists to pass the beam's flange weld. It gives **no cut dimension** and does not govern a base-plate rib, a different joint type. At most an analogy; not a normative basis for this joint in v0.1 |
| S2 | **SP 16.13330.2017**, clause **14.1.7** and **Table 38** | fillet weld leg bounds: `kf ≤ 1,2·t` (`t` = the thinner element) and `kf ≥` the Table 38 minimum by element thickness and steel strength; amendment No. 2 refines the case `t ≤ 0,6·T` | same mirrors as S1; Table 38 values interpreted in the public [buildingclub.ru summary](https://buildingclub.ru/katety-svarnyh-shvov-soglasno-sp-16-13330) | These bounds govern **the weld**, under conditions (joint type, loading, steel grade) the model does not record. They are not a corner-cut sizing formula. They also do not turn a 10 mm cut into a 10 mm weld. v0.1 does not validate weld adequacy at all (section 3.3) |
| S3 | **EN 1993-1-8:2005** (Eurocode 3, joints), **§6.2.6 "Column bases"** | design resistance of column bases: base plate bending, concrete bearing, anchor rods; stiffened components as T-stub equivalents; welds by §4 | [Full text PDF](https://www.phd.eng.br/wp-content/uploads/2015/12/en.1993.1.8.2005-1.pdf); BS EN 1993-1-8:2005 confirmed as the widely adopted edition, with a second-generation revision and national annexes behind it | A **design** code (resistance of the joint as designed). It prescribes no detailing dimension for a rib corner cut. Applicability depends on the national annex in force; not a detailing source |
| S4 | **AISC Engineering FAQs**, "8. Welding", FAQ **8.2.4** (weld access holes) | the qualitative purpose of access openings: welder access beyond an obstruction, reduced restraint for shrinkage, and avoiding the intersection of orthogonal welds | [AISC Engineering FAQs, 8. Welding](https://www.aisc.org/aisc/solutions-center/engineering-faqs/8-welding/) (retrieved 2026-11-15, quoted in full) | Justifies that **a cut may be needed** (access/clearance); states **no dimension**. Supporting guidance, not a dimensional rule |
| S5 | **AWS D1.1/D1.1M** (Structural Welding Code — Steel), clause **7.21.1** in the current edition numbering (**5.21.1** in the 2000 edition), via AISC FAQ **8.3.8** | fillet-weld fit-up: a root opening ≤ 1/16 in. is permitted without modification; > 1/16 in. up to 3/16 in. is permitted if the weld size is increased by the root opening or the required effective throat is demonstrated; for plate ≥ 3 in., 5/16 in. with suitable backing | FAQ 8.3.8 in the [AISC FAQ page](https://www.aisc.org/aisc/solutions-center/engineering-faqs/8-welding/); the older numbering visible in the public [AWS D1.1:2000 copy](https://law.resource.org/pub/us/cfr/ibr/003/aws.d1.1.2000.pdf) | **Nonzero separation is not automatically an invalid weld.** This is a *permitted-gap* regime for **weld sizing**, not a corner-cut dimension and not a contact requirement. Imperial units; edition-dependent clause numbering. The strongest candidate basis for a future `WELD_WITHOUT_CONTACT` permitted-gap rule — but it is **not pinned as a supported rule in v0.1** (section 3.3) |
| S6 | **AWS D1.1/D1.1M Table 8.1** (permitted fillet weld underrun), via AISC FAQ **8.3.4**; profiles in §7.23 | a fillet weld may underrun its nominal size by 1/16–1/8 in. (by weld size) without correction, if the undersize portion ≤ 10 % of the weld length | same AISC FAQ page | A tolerance **on the deposited weld**, measurable only against fabrication records the model does not have; not checkable from the model in v0.1 |
| S7 | **EN 1090-2** (execution of steel structures), welding fit-up tied to EN ISO 5817 quality levels by execution class | search-level evidence of a quality-level-based root-gap regime (an EXC3/quality-level-B cap of 2 mm for `t > 3 mm` per an SCI/BCSA guidance note surfaced in search) | no clause-level retrieval achieved in this slice; the guidance-note snippet carried no stable retrievable URL | **Candidate, not verified.** No clause is pinned, so EN 1090-2 contributes nothing to the supported set in v0.1. A later slice must retrieve the exact clause (or drop it) before any use |
| S8 | **AISC Design Guide 1** — 2nd ed. 2006 (Fisher & Kloiber, "Base Plate and Anchor Rod Design"), 3rd ed. retitled "Base Connection Design"; revision research in the public [AISC report by Kanvinde (2022)](https://www.aisc.org/media/1x2bmccf/aisc-lrr-2022-01_kanvinde_column-bases.pdf) | design of base plates and anchor rods: plate sizing by bearing and bending, column-to-base-plate welds, anchor rod design | editions and scope confirmed via search; the Kanvinde report is the official public document | **Design guidance** for load-carrying sizing of the joint, not a detailing code; it does not size rib corner cuts. Welds of column-to-base-plate are designed, not dimensioned for clearance here |

### 3.2 Findings of the research

1. **No retrieved public source establishes a universal corner-cut range or an automatic upper
   bound for this joint.** The proposed `K…K+5 mm` range has no normative basis and stays
   removed (#634). No source justifies declaring a 20 mm cut wrong merely because the weld leg
   is 10 mm — that comparison is only legitimate against the **recorded 10 mm requirement**.
   A clearance minimum (S5) never establishes a maximum cut.
2. **Existence of a cut** is normatively supported for a *different* joint (S1: welded beams'
   transverse stiffeners over continuous flange welds). For the base-plate rib, the justification
   is qualitative only (S4: access, restraint, avoiding orthogonal weld intersections) plus the
   owner's explicit requirement. v0.1 therefore checks cut existence and size only where an
   explicit requirement is recorded; the SP clause remains an analogy and is not loaded as a rule.
3. **Weld-leg adequacy is not validated in v0.1.** Real limits exist (S2, S6), but applying them
   needs applicability conditions — joint type, loading, steel grade, fabrication records — that
   BeamCraft does not record. A requested weld-adequacy check stays `unknown` until a slice pins
   a supported rule with those inputs; green geometric checks do not certify the weld.
4. **The applicable governing standard is a per-project choice**, not a product default:
   SP 16.13330.2017 for a Russian project, the Eurocode line (EN 1993-1-8 with its national
   annex and EN 1090-2 for execution) for a European one, AISC 360 with AWS D1.1 for a US one.
   S3/S5/S8 are design or execution sources, not interchangeable constants. The contract keeps
   the rule context explicit (section 6) instead of silently picking one.
5. **Permitted-gap regime**: the only retrieved, quotable rule of this kind is S5. It supports
   the general statements "a small nonzero gap is permissible" and "a larger gap demands a weld
   size increase or a demonstrated throat". Because BeamCraft does not model deposited weld size
   adjustments, applying S5 as a supported rule is deferred; until then `WELD_WITHOUT_CONTACT`
   runs only against explicit owner gap requirements (section 2.1).

### 3.3 Consequence for the supported set

The supported set of v0.1 is: the geometric rules and the owner-constraint rules of section 2.1.
It contains **no normative rule**. A normative rule enters the supported set only when a later
slice adds, in this contract: the pinned document, edition and clause; the joint types it
applies to; the inputs it requires; and its retrieval. Until then every check whose remaining
content is normative reports `unknown` with reason `no_supported_rule` — explicitly, and in
every report that requests it.

## 4. Owner requirements: stored inputs

### 4.1 What is recorded

Requirements are **model data**: they live in the store, are carried by revisions like authored
inputs, are created and edited only by explicit commands, and are never inferred from geometry,
from a weld, or from another requirement. Nothing in the check harness writes requirements.

A **corner-cut requirement** (the sample's case) records:

- `id` — typed UUIDv7;
- `kind` — `corner-cut`;
- `target` — the rib element UUID plus the two neighbour element UUIDs that sandwich the corner
  (for the sample: the base plate and the column). The corner itself is **derived, not stored**:
  on every run the harness re-derives the rib's lower inner corner adjacent to both neighbours
  from the final evaluated geometry (section 4.3);
- `required_mm` — the required cut size (the sample: 10.0);
- `tolerance_mm` — the stated tolerance on the comparison (section 7.3);
- `upper_bound` — `none` (the default) or an explicit recorded standalone maximum with its
  own tolerance. The recorded `required_mm` already bounds the cut in both directions: its
  acceptance band's upper edge (section 7.3) is the basis of `CORNER_OVERCUT` and its lower
  edge the basis of `CORNER_NOT_CUT` — the owner's own recorded size is the upper bound, so
  no separate and no normative maximum is needed or invented. A recorded `upper_bound`
  replaces the band's upper edge when the owner states a standalone "no more than X" limit;
- `basis` — `{ source: "owner" }` and an optional note (the sample: "owner's requested corner
  cut for this joint"); never a normative citation, because none exists for this joint
  (section 3.2);
- purpose — `clearance` (space for the joint) or `access`; the sample is `clearance`.

A **gap requirement** records, for one declared connection (section 5): permitted minimum and
maximum gap with tolerances, and basis `{ source: "owner" }`. It feeds `WELD_WITHOUT_CONTACT`
in v0.1 without any normative rule.

A **derived requirement** (section 15.5) records, for one target element and one world axis,
one size the calculator derived: the pinned rule, the inputs as given, the name of the rule's
result, the value, the tolerance on the comparison and what the inputs were read from. Its
basis is the rule, not the owner's word: the calculator re-derives the value from the recorded
rule and inputs when the requirement is created, and refuses what the rule does not give.

Other requirement kinds are refused at admission in v0.1; unknown kinds never pass silently.

### 4.2 Independence and recalculation

The 10 mm cut requirement is independent of any weld leg and of any other requirement. Changing
a weld leg recomputes **dependent checks** (a clearance check may turn red) but must not
silently change the requirement. If a requirement and a dependent check conflict, the report
explains the conflict; nothing is rewritten. Dependent requirements recomputed from recorded
inputs and the current model on every run are computed values and are labelled as such in the
report; a computed value never replaces its recorded input.

### 4.3 Targeting and ambiguity after edits

Requirements target elements by UUID and neighbours by UUID. On every run:

- **resolved** — the target element exists in the checked revision and the corner derivation
  finds exactly one candidate corner adjacent to both neighbours: the check runs;
- **unresolved** — the element is missing, or the derivation finds zero or several candidates
  (deleted rib, edited contour, relocated or replaced element): the affected finding is
  `unknown` with reason `target_unresolved` and the missing/ambiguous inputs named. The
  requirement stays recorded; the harness never auto-retargets it, never deletes it, and never
  picks a nearest corner as a repair.

A weld elsewhere between the same parts never satisfies or invalidates a corner requirement:
the requirement's target is the corner, and a distant weld does not address it.

### 4.4 The dependent weld-clearance check at the corner

The corner-cut requirement of section 4.1 locates one corner; the weld that passes it is a
model fact, and the space the cut frees for that weld is a **dependent check** (section 4.2):
changing a weld leg recomputes it, and the recorded requirement is never rewritten from it
(#723). The basis is geometric; no normative number enters it, and a green clearance never
certifies the weld.

**Which weld counts.** Among the model's welds connecting the two recorded neighbours, the
judged weld is one whose local attachment is validated (section 5.1) and whose authored path
passes the derived corner: the corner lies within the product tolerance of one of its runs. Only a
fillet weld is judged: the identity below is that of a fillet, so a groove weld counts as no
qualifying weld.
A validated path that misses the corner is a weld elsewhere between the same parts (section
4.3): it produces no corner finding. With no qualifying weld and no unvalidated weld between
the neighbours the clearance check is `not_applicable` for that requirement — an established
absence. A weld between the neighbours whose attachment stays unvalidated (a pathless A06
weld, or a path that misses both surfaces) leaves the clearance `unknown`
(`attachment_unvalidated`) when no qualifying weld exists: the model cannot establish whether
that weld passes the corner. The independent size checks `CORNER_NOT_CUT` and
`CORNER_OVERCUT` are unaffected in every case.

**The geometric identity.** The weld fillet at the corner is rebuilt from the record: the
right-triangle fillet cross-section the recorded A15 weld solid is built from, with both legs
equal to the recorded size `K`, anchored with its right angle at the derived corner, its legs
along the derived corner's two contact lines — the contact lines of section 7.1, which run
along the two neighbour surfaces — translated along the qualifying weld's validated path
without re-orientation. That placement is the one placement of this check; the recorded A15
solid itself sits at its own path start by the A15 frame rule and is not the judging geometry
(section 7.1). The verdict is read on the **admitted leg**, the measure of section 7.1
(#725): the largest `k` for which the fillet triangle of leg `k` at this corner — one vertex
at the corner, the other two at distance `k` along the two contact lines — contains no rib
material of the final evaluated body **over the rib's full thickness**. The recorded leg `K`
is compared with the admitted leg through the unchanged near-threshold rule of section 7.3,
with the **product contact tolerance as the comparison's band tolerance** — the clash rule's
own comparison style, since the clearance comparison records no tolerance of its own: a
recorded leg determinately above the admitted leg is the finding. For a right-angle chamfer
of leg `c` the
admitted leg is its smaller leg, so the identity reduces to `c ≥ K`; a rounding with the same
setback admits less (`R·(2 − √2)` at a right angle) and can fail where the chamfer passes —
the identity reads the final body, never the authored treatment, and no normative number
enters it. The recorded `side` of the weld is named in the finding's basis; the placement
does not consume it — the sides are read from the corner's geometry, and that ceiling is
recorded (section 7.1).

**A distinguishable result.** The clearance finding rides the existing `CORNER_NOT_CUT`
token — the contract already folds the local clearance into it (section 2.1 and 12) — and is
kept distinguishable by its basis, never by a new token: the basis names the derived corner,
the weld record and the geometric identity of this section, and the requirement's
`required_mm` stays the recorded size (section 4.2). The finding reports the admitted leg as
its measurement with the recorded weld leg `K` as the bound it was compared against, named as
coming from the weld record, so it cannot be mistaken for the explicit size requirement. The
basis names the judged weld by its id.

**No fix, and the conflict stated** (#723). A clearance finding never carries a fix: a larger
cut and a smaller weld both repair it, and geometry does not choose a weld size (section 9) —
a chamfer of the weld leg can itself overcut the recorded requirement. Its message says which
repairs remain. A cut `c` clears the weld when `K + δ − t < c` and passes the size check when
`c + δ` stays below the band's upper edge, so once `K ≥ upper edge + t − 2δ` no cut does both:
the message then states that the recorded requirement and the weld leg conflict, and that a
smaller weld or a changed requirement repairs it. Below that bound it states that a larger cut
inside the acceptance band or a smaller weld repairs it.

## 5. Joint intent: declared connections

Joint intent is **model data**, recorded and edited only by explicit commands:

- `id` — typed UUIDv7;
- `scope` — the element UUIDs that form the joint (the sample: base plate, column, ribs);
- `connections` — the declared connections, each `{ a, b, kind, note? }` with element UUIDs
  `a` ≠ `b`; `kind` ∈ `weld | contact` in v0.1 (bolted kinds are refused in v0.1 and arrive
  with the fastener slices).

Intent answers only "what did the owner declare must be connected here". It never infers a
connection from contact, never infers contact from a weld, and never invents intent when it is
missing. Consequences:

- `PART_UNCONNECTED` applies to elements inside a declared scope whose declared connection has
  no connecting element (a weld for `weld`; for `contact`, physical contact within the product
  tolerance). Elements outside every declared scope are **not applicable** for this rule — an
  established absence, not an unknown. A model with no joint intent recorded has no applicable
  connectivity check at all, and the report says so in coverage.
- `CONTACT_WITHOUT_CONNECTION` applies where a declared `weld` connection's parts touch (within
  tolerance) but no weld exists between them at that contact. Contact alone never proves a weld
  is needed, so the rule never fires where no connection is declared.
- `WELD_WITHOUT_CONTACT` applies to a declared `weld` connection whose weld exists but whose
  local gap is outside a recorded permitted range (section 4.1) — or `unknown` where only a
  normative gap rule would decide (none supported, section 3.3).

### 5.1 Local attachment of welds

Finding a weld record between two element IDs does not locate it at the joint. A weld's local
attachment is **validated** against the final evaluated bodies, one authored path point at a
time (#724): a point lies at the declared contact of the two connected parts when either

- it lies within the product tolerance of **both** surfaces — a tight fit; or
- it lies **between the two facing surfaces**: it is outside the material of both parts, the
  opening it spans — the sum of its distances to the two surfaces — agrees within the
  product tolerance with the distance between the two nearest surface points, so the point
  spans the contact rather than air beside it, and those two surface points **face each
  other**: each is the other's nearest point on its own part, within the product tolerance
  (#724). A point lying on one part's surface away from the joint fails the last condition —
  its own surface point is the point itself, and the other part's nearest point lies elsewhere
  on that surface, not across an opening — and so does a point on a part's far face, whose
  nearest point on the other part lies across that part's own material.

The second case is what lets an attached weld bridge an opening of any size: local attachment
does not cap the measurable opening at the contact tolerance, and the gap rule judges the
spanned opening against the recorded requirement. A weld with no path is checked at its placed
solid; a weld whose placed solid cannot be located at the declared joint is **not** locally
attached: the dependent checks (clearance, gap) are `unknown` with reason
`attachment_unvalidated`, while independent checks (the corner requirement, clash,
completeness) are unaffected. A path stored on the weld is a hint for the validation, not
proof.

A weld's line may have several runs (F10 section 2.2). Every point of every run is judged, and a
segment exists only inside a run: the space between the end of one run and the start of the next
is not part of the weld and is never measured.

### 5.2 Recorded shape (slice 3, 2026-11-15)

Joint intent and gap requirements are stored as elements of kind `record`
(`/World/Records/REC_<uuid7>`), created only by `record-create` and removed only by
`delete-element`. An intent record carries its declared scope and its declared
connections — the pairs, one unordered pair at most once, stored per kind
(`weld | contact`). A gap requirement record names its judged declared pair with the
permitted range and the tolerance; the owner basis is fixed in v0.1 and carries no
separate field. Connection notes (section 5, `note?`) are not stored in v0.1. A model
may declare several intents: their scopes merge and their connections concatenate into
the check input. Declared ids are stored verbatim and are not required to exist at
declaration: an id that names no evaluated part reports `target_unresolved`
(section 4.3), and the record is never rewritten.

## 6. Rule context and provenance

A **rule context** names the standards a project's checks are judged against:

```
RuleContext = none | cited { document, edition, clause, purpose }
```

- `none` is the default: only geometric rules and recorded owner requirements apply.
- `cited` records a selection with its full citation. In v0.1 no cited context is consumed by
  any supported rule (section 3.3); recording one is admissible bookkeeping, and findings do
  not claim normative force from it.
- Selecting a context is an owner decision recorded with the requirements; the harness never
  defaults a national code on.

Every finding names its basis: the requirement id, the rule reference, or the geometric
identity. Every check also records its **applicability decision** — `applicable`,
`not_applicable(reason)`, or `unknown(reason)` — in the coverage of section 8. Non-applicability
must be established (a missing requirement, no declared scope, a joint type the rule does not
cover); it must never be used to hide missing inputs.

## 7. Geometric method and tolerances

### 7.1 Method

The candidate method (#634) was to decompose a prismatic part into convex pieces using extrusion
cap triangles and plane-cut half-spaces, then compare with the final closed mesh of the other
part. Slice 2 validated a simpler method that satisfies the same requirements, and the contract
below stays what any implementation must satisfy, not the algorithm:

**Validated in slice 2 (2026-11-15), amended for #722 and #740 (2026-11-17).** The
implementation compares the two **final evaluated closed meshes** directly (`kernel::contact`):
the surface facts — strict crossing, coplanar face contact, edge/point touch, separation,
full containment — are decided by the kernel's exact predicates and are properties of the
surfaces, so they cannot depend on a triangulation or on an artificial decomposition; there
are no internal faces to offset. The measured depth is the sampled measure (#740): the two
meshes' vertices, per-face interior probes (exact midpoint chains), and — per surface edge
(an edge whose adjacent triangles are not coplanar, so the edge set is a property of the
surface) — the midpoint between that edge's consecutive strict crossings of the other shell
(#722's crossing reading, folded into the samples). The edge traversal reaches both a
through-penetration whose overlap carries no vertex or probe of either body (#722) and a
last-place placement dip whose sliver is thinner than a coordinate step (#721); the value is
a deterministic lower bound, invariant under re-triangulations that keep the vertex set, and
never depends on where vertices or probes happen to lie. The crossing run — the largest
inside run of a strictly crossing surface edge, with the intervals decided by exact midpoint
classifications — stays the last resort for a proven surface crossing the samples cannot
read at all; a run that cannot be decided (a flush wall or a graze puts an interval midpoint
on a surface, or a pierce parameter is not representable) reports no value. A proven
crossing that neither measure can read reports `unknown` (`indeterminate`), never a guess.
The adversarial cases of #634 are exercised in `kernel::contact::tests` and
`steel::engine::check::tests`: face contact, edge/point contact, separation, containment
without a surface meeting, corner overlap, rotated placements, diagonal-flip
re-triangulations, and the through-penetration with no vertex of either body inside the
other. Remaining ceilings, recorded here: the sampled measure reads only its samples, so a
surface region no sample reaches can only make the value smaller; the crossing run bounds
each edge's intervals by that edge's strict crossings, so a graze that hides a strict event
— a segment passing exactly through a shared vertex of the other mesh between crossings —
can over-read that one edge's run, while a flush run along a face refuses; and a point
classification whose six axis rays all graze edges/vertices reports unresolved.

The requirements any implementation must satisfy:

- **Decomposition independence.** The result of `PART_CLASH`, contact and gap measurements must
  be invariant under a different valid triangulation of the same body. Artificial internal
  faces of a decomposition are not physical part boundaries: offsetting every convex piece
  inward may introduce gaps along those faces, so any tolerance use must not let the outcome
  depend on where those faces lie. Slice 2 proves this with alternate triangulations of the
  same body.
- **Contact is classified, not assumed.** Face contact, edge/point contact, proximity within
  tolerance and penetration are distinguished and reported as what they are. Clipped surface
  area inside an outward-offset volume is not automatically face-contact area.
- **Hard cases are enumerated, not absorbed**: full containment without surface intersection,
  cavities, holes, plane cuts, rotated placements, and approximation error in rounded or curved
  geometry. Geometry or method the implementation does not support reports `unknown` with the
  reason and the affected elements; bent/curved parts and holes near the joint require
  demonstrated support in slice 2, not an assumption.

**Validated in slice 3 (2026-11-15).** Local weld attachment and the local gap are measured
against the two final evaluated meshes with the kernel's exact point-to-triangle distances: a
weld is locally attached when every authored path point lies at the declared contact — within
the product tolerance of both surfaces, or between the two facing surfaces (section 5.1, #724)
— and a pathless A06 weld has no placed solid at the joint, so it is never locally attached.
The opening at a path point is the sum of its distances to the two surfaces. The gap
requirement applies over the **whole polyline**, not its smallest sample: the lower bound
judges the minimum opening, and the upper bound judges the maximum. A measured point outside
the acceptance band proves a failure. Passing requires bounds covering every segment;
unresolved coverage or an exhausted work budget stays `unknown` (`indeterminate`).

**Amendment for #749.** Segment bounds use the distance function's geometry: distance to a
surface is 1-Lipschitz, so the summed opening is 2-Lipschitz; distance to any one closed triangle
is convex, so its maximum on a segment is bounded by the larger endpoint distance. Adaptive
subdivision tightens these conservative bounds, with the same mesh uncertainty and physical
band of section 7.3. Exact zero needs a surface proof covering the entire path; endpoint
membership alone cannot prove it across a hole or retreat. A coverage proof that the bounded
method cannot establish remains unknown, never green. Local attachment still consumes the
validated points of section 5.1, including any additional points the gap check visits. The slice-3 ceiling "a permitted range beyond roughly twice the
contact tolerance can never be satisfied by an attached weld" is dropped by #724 (2026-11-16):
the between-surfaces attachment test spans openings of any size, and the span's agreement
check (summed distances versus the distance between the nearest surface points) is what the
near-threshold rule decides.

**Validated in slice 4 (2026-11-16), amended for #725 and #746.** The corner-cut rules derive
the requirement's corner from the final evaluated geometry and the two neighbour bodies on every
run, never from an authored contour vertex: an authored contour edge is a **contact line** of
the neighbour its evaluated wall provably touches along a stretch (at least two distinct
points, in the rib plate's local contour frame, of evaluated rib mesh vertices that provably
touch the neighbour lie on the edge's supporting line; an edge touching at a single point, such
as a contour-authored chamfer's end, is no contact line), and every intersection of one
contact line of each neighbour — itself within the contact tolerance of both neighbour
surfaces — is a candidate corner. A chamfer authored as corner parameters, as contour points,
or as a plane cut leaves the same contact lines and receives the same candidates. Exactly one candidate is judged; zero or several are `unknown`
(`target_unresolved`), and a wall vertex at a neighbour's contact band edge keeps the
candidate set from being established (`indeterminate`); a faceted arc vertex between a
rounding's tangent points lies on no contact line and decides nothing.

The cut is measured on the rib's final body over its full thickness by two values (#725's
measure): the **admitted leg** — the largest `k` for which the triangle with one vertex at
the derived corner and the other two at distance `k` from it along each neighbour's surface
contains no rib material; for a chamfer it is the smaller leg, for a rounding of radius `R`
at a right angle `R·(2 − √2)` — and the **largest setback** — the larger of the two
distances from the corner to where the rib's final body first meets each neighbour; for a
chamfer the larger leg, for a rounding `R`. The setbacks are read at the evaluated vertices
provably touching each neighbour on one of its contact lines: the tangent points sit on the
authored edge lines and the arc facets between them lie on no line, so the setbacks never
follow the arc faceting. The admitted leg is the least projection sum onto the corner's two
contact lines over all evaluated mesh vertices inside the corner's forward quadrant, scaled
by the corner angle — sampled on the body, so a value sits within the body's reported mesh
bound. A rounding and a chamfer with the same setbacks differ in the admitted leg: that is
the non-equivalence #634 describes. The admitted leg goes through the acceptance band
`[required − tolerance, upper edge]`'s lower edge — determinately below is `CORNER_NOT_CUT`
with `measured_mm` the admitted leg — and the largest setback through its upper edge, which
the recorded standalone `upper_bound` replaces — determinately above is `CORNER_OVERCUT`
with `measured_mm` the largest setback; both findings are reported when both hold, and an
interval straddling a band edge stays `unknown` (`indeterminate`), with the near-threshold
rule and `δ = max(mesh bounds, t/2)`. Both values are reported as the named `admitted_leg`
and `largest_setback` entries of the finding's `bounds` (section 8.1). Recorded ceilings of
that reading: the values are sampled at evaluated vertices, so a retreat with no vertex of
its own is not measured; the standard two-corner shapes (a rib flush with the neighbour
face) report several candidates before the measurement runs; and the derivation reads the
authored plate contour's edge lines, so a rib that is not an authored plate reports
`target_unresolved`. The one unambiguous repair of `CORNER_NOT_CUT` (section 9) sets the
required chamfer at the authored vertex the derived corner maps back to, and is offered only
when the rib carries no plane cut, that vertex exists, its treatment is absent or a chamfer,
the adjacent vertices carry no treatments, the corner really turns, and the required leg fits
both adjacent edges.

**Added by #723 (2026-11-16).** The dependent clearance check (section 4.4) reads its
admitted leg from the final body with the kernel's contact facts: the fillet triangle of leg
`k` grows from the derived corner along the corner's two contact lines — the contact lines
the corner derivation (above) establishes for the two neighbours, which run along the
neighbour surfaces — and whether a triangle of a given `k` contains rib material is decided
by the same contact decision class as `PART_CLASH` (point containment against the rib's final
mesh, with the near-threshold rule at the band edge). The verdict compares the recorded weld
leg against that admitted leg through section 7.3, never the raw penetration depth: at a
right angle the penetration of an oversized fillet scales the leg deficit by `1/√2`, so a
depth-based band would silently rescale the tolerance.
Recorded ceilings: the fillet cross-section is translated along the qualifying path without
re-orientation and does not re-orient by the weld's recorded `side` (the sides are read from
the corner's geometry, section 4.4), and the recorded A15 solid stays the weld's own placed
body — anchored at its path start by the A15 frame rule — not the judging geometry.

**Amended by #741 (2026-11-17).** A **coincident face** — a pair of meeting triangles, one
of each shell, in one exact plane, overlapping in area and facing the same way — proves an
interior overlap: both closed, consistently oriented shells keep their material on the inward
side of the shared area. A duplicate part shares every face this way, and no edge crosses the
other shell while every vertex and face probe lies on the other surface, so before this
amendment the pair read as touching and green; a copy shifted by less than the contact
tolerance read only its slivers. The contact facts record the coincident face and keep
scanning, so a strict crossing found elsewhere still decides the relation as a surface
crossing; without one the relation is an overlap without a surface crossing. Its depth starts
on the shared faces: from each face probe of a triangle with a coincident partner, the
segment along the inward normal runs inside both shells until it first pierces either
surface, and the midpoint of that first interval, kept only when the exact containment
classification places it strictly inside both shells, is measured to the other shell's
surface. The deeper of this and the sampled measure is the reported depth — a deterministic
lower bound, never the length of the ray. Ceilings: a duplicate thinner than twice the
contact tolerance (a sheet under 1 mm) reads at most half its thickness and stays
`indeterminate`, never green; a probe whose ray parameter is not representable, or whose
midpoint the classification leaves unresolved, contributes nothing; and rotated meshes are
re-admitted from their evaluated vertices without re-certification, so a near-degenerate
sliver whose orientation flips in rounding could read as a coincident face.

**Amended by #721 (2026-11-17).** The contact decision's boundary case is decided at the
shell level: a segment that pierces the other shell's plane exactly on a triangle's edge or
vertex proves a crossing only through the local surface around the point — the star of
triangles sharing that edge, or all triangles at the shared vertex — each of whose planes the
segment must pass through transversally at the point. A segment running along one of those
face planes (a contact face's cap diagonal grazing a wall exactly at its bottom edge), or
leaving the surface at a rim where the star has no continuation, touches the shell: exact
face contact reports `Touching` with `face_contact` wherever the footprint lies, and the
result is invariant under a different valid triangulation. The measured penetration depth
samples, besides vertices and per-face probes, the midpoint between consecutive transversal
pierce points of each edge through the other shell: the sample that measures the last-place
dip of an evaluated quarter-turn placement into its host, whose sliver no vertex or face
probe reaches (the sample's coordinate is a plain measurement; the strict containment
classification filters it, and the value stays a deterministic lower bound). A flush pair
whose surfaces meet while part of one body reads strictly inside and part outside is a
proven interior overlap without a surface crossing; only under `Separated` do mixed
containment answers stay the defensive error they were.

### 7.2 Two tolerance layers, kept separate

- **Numerical robustness** is the kernel's own: exact predicates for orientation and
  intersection decisions. It decides *geometric predicates* (intersecting, inside, touching the
  exact model) and is never tuned to make a physical answer come out right.
- **Mesh approximation bound** is a computed, per-body quantity: the maximum deviation of the
  evaluated mesh from the exact bounded surface (profile discretization and plane-cut
  triangulation contribute; flat prismatic faces contribute zero). It is recorded per checked
  body and reported with measurements, not replaced by a constant.

### 7.3 Physical tolerance and the near-threshold rule

The **product contact tolerance** `t` (default 0.5 mm, owner-adjustable per project) is a
product decision about what counts as touching. It is **not a normative dimension**: it makes
deterministic the distinction between contact, clearance and penetration for modelling purposes,
and it is reported with every result.

**Near-threshold rule.** A comparison of a measured quantity `m` against a bound `b` (a
requirement size, a permitted-gap end, the clash threshold) first forms the **acceptance
region** from that bound and its recorded tolerance: a recorded `tolerance_mm` widens the band
to `b ± tolerance_mm` (a required size accepts `|m − b| ≤ tolerance_mm`; a maximum accepts
`m ≤ b + tolerance_mm`; no recorded tolerance leaves the bare bound `b` as the only edge). The
uncertainty interval is `[m − δ, m + δ]`, where `δ = max(mesh_bound_of_measurement, t/2)` — the
mesh approximation and half the contact tolerance together. Then:

- pass/fail only when the interval lies **strictly inside** the acceptance region or **strictly
  outside** it — that is, `δ` is tested at the band edges of the acceptance region, and the
  recorded `tolerance_mm` therefore widens what is accepted, not just what is reported;
- a band edge at or below the physical floor of the measured quantity cannot straddle (#724):
  no physical value lies beyond it. A measured gap is never negative, so a permitted-range
  lower edge at or below zero is never tested — only the upper edge decides there. A measured
  zero still carries `δ`, so it passes `[0, max]` only when `max + tolerance` exceeds `δ`;
- an **exact contact at the weld** is not a measurement (#724): when the exact predicates prove that every segment of the
  polyline lies on both surfaces, the parts meet along the whole path and the opening is exactly zero, with no physical tolerance band around it.
  It passes any range whose lower edge `min − tolerance` is at or below zero — "contact
  required" `[0, 0]` with no tolerance included — and fails a range that requires an opening.
  A path in a thin opening, however thin, is outside both materials and keeps the measured
  rule;
- `unknown` with reason `indeterminate` and the measured value reported, when the interval
  straddles a band edge — a near-threshold result never silently resolves to pass or fail, and
  its resolution must not depend on artificial decomposition boundaries.

The sample's tolerance on the 10 mm requirement is an explicit recorded `tolerance_mm`: the
acceptance region is `10 ± tolerance_mm`, and its upper edge is the overcut basis — the
20 mm-cut acceptance case reports `CORNER_OVERCUT` with measured 20 mm and required 10 mm,
strictly above the band and "subject to the recorded tolerance" in the literal sense of the
rule above. The upper edge here is the owner's recorded size, not a derived or normative
maximum (section 3.2); a recorded gap requirement's permitted ends are bounded the same way.
Where a rule measures two values against the two edges of one band (the corner-cut rule's
admitted leg and largest setback, section 7.1), each edge is tested with the near-threshold
rule against its own value, and the two findings are independent.

## 8. Findings and report semantics

### 8.1 Command and reply

`check-model --store ROOT [--element UUID] [--offset N] [--limit N]`, a read command. The reply
names the **checked revision** (the committed head at the moment the check starts; section 10)
and the scope (whole model, or the named element's subtree), then:

- `status` — `green | red | unknown` overall; red if a checked applicable rule fails, otherwise
  unknown if a requested applicable check cannot be completed, otherwise green;
- `counts` — per rule, over the **whole checked scope**, not just the returned page;
- `coverage` — every element of the scope in exactly one bucket: `checked`,
  `not_applicable(reason)`, `unknown(reason)`; plus the limitations paragraph (what the
  supported set does not cover — e.g. weld adequacy, unsupported geometry);
- `findings` — one page.

A **finding** carries: `rule`, `status` (`fail` or `unknown`), `elements` (IDs and names),
`message`, the basis (requirement id and/or rule reference, or the geometric identity),
`measured_mm` / `required_mm` where meaningful, the applicable tolerances and mesh bounds,
`missing_inputs`, and a nullable `fix` (section 9). Where several dimensions and bounds apply
(one measurement against several recorded bounds), they are a named array of
`{bound, tolerance, source}` entries, not a single collapsed number; the corner-cut findings
report their two measured values the same way, as the named `admitted_leg` and
`largest_setback` entries of that array beside the recorded bounds, with the measurement
uncertainty as the entry's tolerance and `"measured"` as its source.

Pagination (`--offset`, `--limit`) affects only the `findings` page; status, counts and
coverage always cover the whole checked scope, so paging never hides a red or unknown overall
status.

### 8.2 Exit codes

`0` for green and yellow, `2` for red. A yellow (unknown-overall) exit 0 still means *not
checked*, not passed. Operational failures stay on the existing refusal path and are
distinguishable **by reply shape**: a refusal is an `outcome: "rejected"` JSON, while a red
check reply is a completed check reply — both may carry exit 2, because 2 is already the CLI's
generic refusal code. Scripted consumers branch on the reply, not on the code alone. Slices
2–5 must not repurpose other exit codes to work around this.

## 9. Optional fixes

A finding's `fix` is present only when the intended repair **and all its inputs** are
unambiguous; otherwise `fix` is `null` with an explanation and the missing inputs named.
Geometry alone never selects a material grade, a new weld size or a connection type — those
require recorded inputs the model must already contain.

- A supported repair names its command and arguments and states its effect. For
  `CORNER_NOT_CUT`, `set-plate-corner` is offered only when the appropriate authored vertex
  exists and changing its treatment produces the required final shape; contour-authored cuts
  may need contour reconstruction, and when a safe complete repair is not available the fix is
  `null`. Parameterized chamfers, contour-authored chamfers and plane cuts that produce
  equivalent final geometry receive equivalent results; a rounding with equal setbacks is **not**
  equivalent (different freed space at a right-angle corner) and must not receive the same fix.
  The dependent weld-clearance finding of section 4.4 carries no fix at all (#723).
- The workflow is: apply one fix, **recheck**, then select the next fix — commands from an
  earlier report may no longer apply. There is no promise that blindly executing every hint
  reaches green; a contact that does not require a weld never receives an unconditional
  `create-weld` fix, and a permissible weld gap passes its applicable gap rule.

## 10. Revision binding and batch behaviour

- `check-model` checks a **committed revision**: the head at the moment the check starts,
  named in the reply. No unpinned head is checked implicitly after completion; every status in
  the reply belongs to the named revision. Geometry, requirements and weld records are all
  read from that same verified snapshot; none is obtained by reopening the current head.
- **Drafts are not checked in v0.1.** Batched operations are drafted and have not published a
  revision; reading the saved head would check the wrong model. Draft checks report *not
  performed* with an explicit `unknown` reason (`draft_not_evaluated`). After a successful
  `batch-commit`, the resulting revision is checked (the slice 5 integration), not the pre-batch
  head.
- Reads inside a batch see the committed store (a #634 finding on the separate batch route): a
  `check-model` invoked inside an open batch reflects committed state, and the report states
  that the draft is not part of what was checked.

## 11. Summary in write replies (spec for slice 5)

A successful write operating on a model store gains a short `checks` summary: the checked
revision, overall status and counts. Non-negotiables:

- **Revision-specific.** The summary checks the resulting revision, not an unpinned head that
  could have moved since the command completed. A replay checks its recorded result revision,
  including after later edits; if that revision is unavailable, checks are unavailable with
  a reason. The same rule applies to ordinary, session and batch-commit replies.
- **Budget.** The summary fits the existing `print_json` output budget (1 MiB text,
  65 536 tokens of scratch, `LIMIT_EXCEEDED` fallback in `apps/beamcraft-cli/src/report.rs`):
  counts only, never finding pages.
- **Never poisons the write.** A failure of the follow-up check must not turn an already
  successful write into a rejected write or erase its result: the summary reports the checks as
  unavailable with a reason, and the write's exit code is unchanged — the write happened.
- **Routes.** Ordinary CLI and session writes and the separate `batch-commit` route are all
  covered, with explicit handling of routes that return before `dispatch`; a wrapper around
  `dispatch` alone is insufficient.
- **CLI opt-out.** `BEAMCRAFT_CHECKS_SUMMARY=off` omits the `checks` summary from CLI write
  replies for that process. Unset or any other value keeps summaries on. The native window
  receives typed model operation results through the model worker.
- **Delivery note (slice 5).** The seam sits in the CLI dispatcher's tail, which both the
  one-shot process and every session command line answer through, plus an explicit attach in
  `batch-commit`. "Operating on a model store" is resolved to the registry routes whose write
  commands publish model revisions: the modelling, definition, construction and recorded-input
  routes, and the reference and numbering routes. Writes outside that set carry no summary,
  each for a stated reason: the store-level primitives (`put-blob`, `commit-revision`) manage
  blobs and revisions of arbitrary content; `export-view`, `screenshot-view`, `export`,
  `export-bom`, `schedule-export`, the changeset and IFC routes and the drawing documents
  render output files or their own documents; the named-view route stores display state and
  `add-library` writes the named library file; history, coordinator and coordination manage
  compaction, leases and descriptors; `create-project` provisions a fresh store and changes
  no modelled revision (it takes `--parent`/`--name`, no `--store`, so the summary seam does
  not reach it); and the routes that return before `dispatch` (`session`, the batch words,
  `commands`) run no model write in their own process. The summary shapes: a checked model
  reports `revision_id`, `status` (`green | red | unknown`), `counts` per rule and
  `findings_total`; a drafted write reports `status` `unknown` with `reason`
  `draft_not_evaluated` and names no revision; an unavailable check reports `status`
  `unavailable` with the reason — never silently green.

### 11.1 Whole-reply assertion audit and cost honesty

The CLI integration suites assert replies **by path** through the `at`/`text`/`list` accessors
of `apps/beamcraft-cli/tests/support/mod.rs`; there is no whole-reply equality assertion in the
support layer. Adding an optional `checks` object to write replies therefore does not
structurally break the existing suites; suites that assert help text, `COMMANDS.md` or exact
counts for a command do change and are regenerated with `BEAMCRAFT_BLESS=1` per the existing
procedure.

**Cost is unmeasured.** A full model check may be expensive; no claim about its cost (for
example, that it merely doubles command time) is established by this slice. Slice 2 measures
the check cost on the sample fixture and records the numbers here before slice 5 ships
summaries. The design constraints above (counts-only summary, checks on the resulting revision
only, opt-out) are what keep the worst case bounded; the measurement decides whether more is
needed.

**Slice 2 measurement (2026-11-15).** Sample fixture: eight 1000×500×10 plates, four stacked
in two layers so that twelve pairs penetrate (the #559 joint shape at small scale); unoptimized
debug build, Apple Silicon. Whole-command wall time of `check-model` on the committed head:
1.2–1.7 s over three runs, dominated by the strict reader's revision verification and layer
parse that every read command performs; the contact decisions themselves are in the tens of
milliseconds for this fixture (12 pairs, 12 triangles per body, box-pruned candidate pairs,
exact-predicate fallbacks far below the budget). No budget or pair cap was hit. The numbers are
a debug-build lower bound on useful work, not a release-build promise; slice 5 re-measures on
the sample fixture before shipping write-reply summaries.

**Slice 5 measurement (2026-11-16, before shipping the summaries).** Same fixture shape
(eight 1000×500×10 plates, material defined, two penetrating layers) in a debug build on
Apple Silicon, as `create-plate` wall time with and without the summary
(`BEAMCRAFT_CHECKS_SUMMARY=off`): 1.59 s with and 1.21 s without, on a store grown to nine
plates by the measured write itself. The delta — about 0.4 s — is the follow-up check of the
resulting revision and is dominated by the same strict reader and layer parse every read
command performs; the check decisions stay in the tens of milliseconds. The summary object
itself is counts only and adds under 0.7 KiB to the reply. The CLI integration suite (real
binary, nextest, debug) ran the full local gate with the summaries on; the recorded receipt
of the slice 5 PR carries the stage times, which is the honest suite-level measurement.

## 12. Sample fixture (acceptance seeds)

The acceptance fixtures follow #634's acceptance list; what slice 1 adds is the recorded shape:

- the sample fixture records the owner's 10 mm corner-cut requirement (target: rib, neighbours:
  base plate and column, `basis.source: "owner"`) and intended connections as joint intent;
  materials and weld inputs are explicitly supplied — a 10 mm cut does not imply a 10 mm weld;
- the initial column-through-plate model with missing cuts and required connections is **red**
  with the applicable `PART_CLASH`, connectivity and `CORNER_NOT_CUT` findings; a missing weld
  must not erase the independently recorded corner requirement;
- a 20 mm cut against the recorded 10 mm requirement produces `CORNER_OVERCUT`, measured 20 mm,
  required 10 mm, subject to the recorded tolerance — the recorded size is the upper bound
  (section 4.1): the fixture records no separate and no normative maximum;
- a corrected, fully specified fixture passes all applicable checks within the supported scope;
  a requested weld-adequacy check stays `unknown` (`no_supported_rule`);
- a weld elsewhere between the same parts does not trigger a corner violation; missing or
  unvalidated local attachment produces `unknown` (`attachment_unvalidated`) for dependent
  clearance checks only.

## 13. Open items for slices 2–5

1. Validate the geometric method (section 7.1) on the adversarial cases and only then fix it as
   the implementation contract.
2. Measure the check cost on the sample fixture; record the numbers in section 11.
3. Pin a normative permitted-gap rule (candidate: S5) or a weld-adequacy rule (candidates: S2,
   S6) — each with document, edition, clause, joint types, required inputs and retrieval — or
   leave them unknown; a context selection alone (section 6) never activates a rule.
4. The owner decision on automatic cut geometry (recalculation versus editing) stays open and
   is recorded in `docs/plan/decisions.md`; this contract assumes it is not granted.

## 14. Approved task requirements

The task runner binds a specification to an initialized project before modelling begins. The
owner or a trusted template workflow prepares and approves the file. The runner supplies the
file path as `BEAMCRAFT_TASK_SPEC` and the approved SHA-256 of its exact bytes as
`BEAMCRAFT_TASK_SPEC_SHA256`. Keep the digest in the runner's trusted configuration and supply
both settings to every BeamCraft process for the task. The process snapshots the validated
specification on first use. An approved change supplies a new digest and starts a new process
or session.

The file is UTF-8 JSON, at most 64 KiB. Version 1 has a `version` of `1`, a `project_id`
UUIDv7, a `requirements` array and an optional `template` object. After template expansion
there must be 1 to 128 requirements. Each requirement applies to the specified model fact
even if the builder omits its target or associated record. This follows the distinction
between applicability and requirements in the [buildingSMART IDS specification guide](https://github.com/buildingSMART/IDS/blob/development/Documentation/UserManual/specifications.md).

| Requirement `type` | Other fields | Evidence checked |
| --- | --- | --- |
| `element` | `id`, `kind` | An active element has the specified UUID and element kind. |
| `absent_element` | `id` | No active element carries the specified UUID. |
| `attribute` | `path`, `name`, `value` | A composed prim has the specified typed value. Value checks can require an authored operation record, such as `steel:cut:operationId`. |
| `relationship` | `path`, `name`, `targets` | The composed relationship has exactly the specified ordered prim paths. |
| `layer` | `name`, `sha256` | The verified manifest contains the named layer with the approved digest. |
| `corner_cut` | `target`, `neighbours`, `required_mm`, `tolerance_mm`, `purpose`, optional `upper_bound` | The active rib and both neighbours are present. A unique model record agrees with the approved requirement. The final geometry independently meets the approved dimension. The optional `upper_bound` carries `max_mm` and `tolerance_mm`. |
| `required_check` | `target`, `check` | An explicitly requested assessment outside the supported evaluators is reported as `unknown` with `TASK_CHECK_UNSUPPORTED`. |

The `column_base_v1` template requires `type`, seven distinct element IDs in the fields
`footing`, `pedestal`, `base_plate`, `column`, `rib_a`, `rib_b`, `assembly`, and the
dimensions `required_mm` and `tolerance_mm`. It requires the six parts in the same assembly
and a clearance cut at both inner rib corners adjoining the base plate and the column. This
template represents the #559 model with the footing and pedestal authored as columns. Its
dimensions are supplied by the approved task. Extra requirements can specify the plate
thickness or a recorded column trim. [fork issue axisrow/BeamCraft#559](https://github.com/axisrow/BeamCraft/issues/559)

For each approved corner, a missing record produces `TASK_CORNER_RECORD_MISSING`. A different
size, tolerance, purpose or bound produces `TASK_CORNER_RECORD_MISMATCH`. BeamCraft measures
the final solid against the approved dimensions in either case. A missing part or a contradicted
model fact produces `TASK_MODEL_MISMATCH`. The verdict is `red` if any known requirement
fails. Ambiguous geometry, invalid or unreadable approval, partial scope and unsupported
assessments produce `unknown` when no known failure applies. A standalone geometry check with
no task configuration reports `task.status: "unknown"` and `TASK_APPROVAL_MISSING` alongside
the ordinary geometry status.

Task-bound replies carry the verified revision ID, manifest digest, status and approval
digest when available. `task.findings` reports task facts with a stable code, target, expected
and actual values. A requirement index addresses the approved array followed by the template's
expanded requirements. Large values may be summarized in diagnostics. `findings` contains
the Q03 geometry diagnostics and `findings_total` counts those diagnostics. Write and export
summaries include `unchecked` rows with the affected elements and reasons for unavailable
geometry checks.
`check-model --revision UUID --offset N` reads a retained result even if the head has moved.

Successful model writes and store-backed exports return `checks` alongside their operation
outcome. They keep their normal exit codes for red and unknown results. An open batch
reports `draft_not_evaluated` until the commit evaluates the published revision. A completed
check of the committed store preserves the open batch even when the check is red. When an
adapter cannot identify a verified model revision, its successful result carries an
`unknown` reason.

Task-bound write and export replies include the first 32 geometry findings and unchecked
element rows. BeamCraft sends subsequent pages
automatically as JSON lines on stderr with `outcome: "task_checks"`. Each page identifies
the same revision and approval digest, with an `offset` and `next_offset`. A binary
`export-view --out -` result keeps its bytes on stdout and sends its checks on stderr. The
same channel carries checks that exceed a command or script reply's budget. The task runner
must capture both streams and deliver the check reports to the model. The legacy
`BEAMCRAFT_CHECKS_SUMMARY=off` setting applies to standalone model checks.

The CLI command registry is the operation inventory. `beamcraft commands` exposes the
current command names, families, access and options. The #559 audit covers write entries
taking `--store`, `--workspace-dir` or `--model-store`, as well as the project creation, batch
commit, script and early export routes. Real-binary coverage of the #559 reproduction
exercises part creation and deletion, trim, assembly membership, authored records, revision
reads, session and batch updates, publication, and IFC and view exports.

### 14.1 Delivering a checked task screenshot

The task launcher supplies the approved inputs to the builder before it prepares the script.
It invokes `beamcraft run-script --store ROOT --file COMMANDS.json --task-screenshot FILE.png`
and uses this command's result for delivery. For #559 the approved inputs name both ribs
and require 10 mm inner corner cuts with a 1 mm tolerance.

Before executing any script line, the command validates the approval and checks that its
project ID matches the initialized store. Missing or invalid approval returns a rejection
with `checks.status: "unknown"` (reason `TASK_APPROVAL_MISSING` when both settings are absent).
A valid specification for another project returns `red` with `TASK_PROJECT_MISMATCH`.
Both refusals exit 2.

After the script, the command checks the whole committed result and includes the final
`checks` summary in the script reply. That summary names the checked revision, manifest
digest and approved specification digest. A final verdict of `red` or `unknown`, a refused
script command, or a batch abandoned at the end of the script exits 2 before rendering.
The committed revisions and their diagnostics are available for correction.

For a successful script with a `green` verdict, the native renderer checks the loaded view
snapshot against the checked manifest digest before writing the PNG. It draws the snapshot
with the default camera, catalogue colours and grids from that snapshot. The screenshot
result appears under `task_screenshot`; a mismatch refuses with `BASE_REVISION_MISMATCH` and
creates no PNG. Exit 0 in this mode requires a saved screenshot for the checked revision.
The launcher delivers the PNG together with its check result. Ordinary scripts, saves,
publication and diagnostic exports retain their check and exit behaviour.

## 15. The dimension calculator (fork issue 858)

Added 2026-12-18 by slice 1 of [fork issue axisrow/BeamCraft#858](https://github.com/axisrow/BeamCraft/issues/858). Rule 1 of
section 1 keeps its meaning — the product invents nothing — and gains a second source beside the
recorded requirement: **a derivation by a pinned rule from stated inputs**. `calc` is read-only:
it changes no model and records nothing. The derived requirement as a `record-create` kind and
`check-model` against it are section 15.5 (added 2026-12-19); the audit `check-calculations` is
section 15.6 (added 2026-12-25); the `model` skill (`skills/beamcraft-model`) tells the agent to
compute with `calc`, record what it derives and finish with both checks (added 2026-12-26). The
design note is [`docs/design/calc.md`](../design/calc.md).

### 15.1 Rules

- **Geometry** rules rest on a geometric identity or on the engine's member frame
  (`geom::MemberFrame`, F06 section 4) and carry no normative number.
- **A standard rule enters the supported set only with a row of section 15.2**: document,
  edition, clause, inputs and retrieval. A rule id that is not pinned is refused (`NOT_FOUND`)
  with the pinned ids named, never guessed.
- **A number the clause leaves to a design calculation is refused** (`DEPENDENCY_UNAVAILABLE`)
  with that named. It is a missing input like any other, never "unreadable".
- **A section is its centred rectangle.** The member rules assume material at +h/2 and −h/2 on
  the vertical through the axis. `--profile` refuses for them a family without those faces — an
  angle, a Z, an omega section, a custom outline — and says why; `section-frame`, which needs
  only the box, takes every shape. A zero-length vector between two points is refused too: it
  has no direction.
- The applicable standard is a per-project choice (section 3.2, finding 4). Every pinned rule
  carries its standard in its id, and no standard is selected by default.

### 15.2 Pinned rules of SP 16.13330.2017

Retrieved 2026-12-18 from the public text mirror of section 3.1 (the mirror #634 cites), read as
consolidated with its amendments up to No. 6. Facts are re-entered as our own data; no text or
table is copied. `d` is the **hole** diameter, `t` the thinner and `T` the thicker element.

| Rule | Clause | What it establishes | Inputs | Not computed |
|------|--------|---------------------|--------|--------------|
| `sp16-2017-bolt-spacing` | 14.2.2; Table 40, items 1 and 2, as amended by Changes No. 5 and No. 6 | least centre distance in any direction 2,5d, and 3d at Ryn of 540 N/mm² and above; least edge distance along the force 2d, and 2,5d on the same condition; across the force 1,5d at a cut edge and 1,2d at a rolled edge; greatest distances: the smaller of 8d or 12t in outer rows, 16d or 24t in middle rows in tension, 12d or 18t in compression, and 4d or 8t from an edge | `d`, `ryn`, `edge`, `t` | item 3 (staggered bolts, u + 1,5d), item 2g (1,3d in a friction connection), note 2 (1,35d for a single-bolt lattice connection) and note 5 (reduction by 14.2.9) |
| `sp16-2017-hole-diameter` | 14.2.8; Table 40, note 1 | class A: d = db; class B: db + 1 mm in the structures the note names, db + 1, 2 or 3 mm otherwise | `db`, `class`, `clearance` | the clause leaves the choice among 1, 2 and 3 open: the clearance is an input, and one outside that set is refused |
| `sp16-2017-fillet-weld` | 14.1.7 a), b) and d); Table 38 in the edition of Change No. 2 | kf at most 1,2t; least by joint type and T: 3, 4, 6, 10, 12, 16 mm for a T-joint with two-sided fillets, a lap and a corner joint and 3, 5, 8, 12, 16, 22 mm for a one-sided joint at T of 4–5, 6–10, 11–16, 17–22, 23–32 and 33–40 mm, while t is at least 0,6T; a lap of at least 5t | `t`, `T`, `joint` | above 40 mm, and when t is below 0,6T, the least leg is fixed by the calculation (notes 2 and 3) and is refused as named; 0,9t on a rounded edge (a), second sentence), the least length of c), and e) to g) |
| `sp16-2017-truss-gap` | 15.2.3 | the gap between the edges of a lattice member and the chord at a node of a welded truss with gussets: (6t − 20) mm, at most 80 mm | `t`, the gusset | welded trusses with gussets only |

### 15.3 Correction to section 3.1

Source S2 describes the Table 38 minimum as given "by element thickness and steel strength
class". In the edition of Change No. 2 the table has no strength column: its rows are the joint
type and its columns T. Whether the table applies is decided by t against 0,6T (its footnote and
note 3), not by the steel grade.

### 15.4 Not pinned

- The stiffener proportions of 8.5.9 and 7.3.3: the width formulas were read, but the thickness
  formula is an image in the retrieved mirror, so no stiffener rule enters the supported set
  until a text retrieval records it.
- Every clause of EN 1993, AISC, RCSC and the other standards.
- Structural design and the choice of a section by its loads are out of scope (issue 858); the
  audit of slice 2 names the inputs such a design needs.

### 15.5 Recorded derived requirements

Added 2026-12-19 by the next slice of [fork issue axisrow/BeamCraft#858](https://github.com/axisrow/BeamCraft/issues/858),
and extended the same day to points by its following slice. A value that a source does not show
becomes a requirement once the model must meet it. A value is a size — a length of a rule — or a
point:

```text
record-create --store ROOT --name TEXT --kind derived_requirement --target UUID
    [--axis x|y|z | --measure axis-start|axis-end|top|underside]
    --rule ID --input NAME=VALUE [--input NAME=VALUE ...] --result NAME --required-mm MM|X,Y,Z
    --tolerance-mm MM --read-from TEXT
```

**What is recorded.** One value of one element: the target, the measure, the pinned calculator
rule, the inputs as `calc` took them, the name of the rule's result, the value, the tolerance on
the comparison (section 7.3) and what the inputs were read from — the drawing, the catalogue,
the video, with their places. The measure is what the target's final evaluated body must give:

| Form | Measure | What is judged |
|------|---------|----------------|
| a size, `--axis x`, `y` or `z` | the extent of the body along that world axis | the recorded size |
| a point, `--measure axis-start` | where the member's axis meets the end face of its body at its first axis point | the recorded point `X,Y,Z` |
| a point, `--measure axis-end` | where the member's axis meets the end face of its body at its second axis point | the recorded point `X,Y,Z` |
| a point, `--measure top` | the top surface of the body on the vertical line through the recorded point | the recorded point `X,Y,Z`; its horizontal position is the station |
| a point, `--measure underside` | the underside of the body on the vertical line through the recorded point | the recorded point `X,Y,Z`; its horizontal position is the station |

The record carries the parts of the basis the issue names: the
rule, the inputs and their provenance, and the value they derive. `--read-from` is required: a
derivation rests on inputs that were read somewhere. The record is model data like the other
requirements (section 4.1): it is created only by this command, removed only by `delete-element`,
and nothing in the check writes it.

**Admission re-derives the value.** Before anything is stored, the calculator runs the recorded
rule over the recorded inputs and takes the recorded result. A rule that is not pinned
(`NOT_FOUND`), an input the rule does not take or that is missing, a result the rule does not
give, a result that is neither a length in millimetres nor a world point (an angle, a ratio, a
direction), a value of the other form (a point recorded as a size, a size recorded as a point)
and a value the rule does not derive are refused; the last refusal names both values. The agent
records a value it has already computed, and the product proves it to be the rule's own: a
number computed by hand, or copied from another calculation, never becomes a requirement. The
stored value is then the recorded requirement (rule 2 of section 1): `check-model` compares the
model with it and never recomputes or replaces it, and `check-calculations` recomputes it,
reports a value that is no longer the rule's own and replaces nothing (section 15.6).

**The shape of an input.** A recorded input is `NAME=VALUE`, its name a word of letters, digits
and underscores, as the rule names it: `plate-outline` names `edge_along` and `edge_across`. The
calculator judges whether the rule takes the name. Amended 2026-12-26: the shape admitted no
underscore, so the results of that rule could be computed but not recorded.

**The check.** A size: `DERIVED_MISMATCH` measures the extent of the target's final evaluated
body along the recorded world axis — the difference between its largest and smallest coordinates
on that axis, the body's world box — and judges it against the recorded size through the
recorded tolerance and the near-threshold rule (section 7.3), with the body's mesh approximation
bound as the uncertainty of the measurement. A point: the rule reads the point of the target's
final evaluated body that the measure names and judges its distance from the recorded point —
the measured point must lie within the recorded tolerance of the recorded one — through the same
near-threshold rule and with the same uncertainty. A pass is no finding. A failure carries the
rule, the inputs, where they were read from and both values — for a point, both points and
their distance — and no fix: whether the geometry or the inputs are wrong is not the check's to
decide. A target inside the checked scope that is no evaluated part, or that the model does not
carry at all, is `unknown` (`target_unresolved`); a target the model carries but the scope omits
is not judged, like any element outside a subtree check. With no recorded derived requirement
the rule is `not_applicable` for every element, and the coverage paragraph says so.

**How a point is read.** Both measures read the final evaluated body, never the authored inputs
alone.

- *The axis end is one plane.* It is the plane of the body that faces the end of the axis, has
  the whole body on one side, and is crossed by the axis inside the body's length. A member
  trimmed by a plane cut therefore ends where the cut is, and the axis of a hollow or an open
  section, which crosses no material, ends where its end face is.
- *A surface is the last point of the line that is on or in the body.* The crossing of the
  vertical line with the body is looked for on the mesh's triangles, which are a measurement
  (section 7.2), and the kernel's exact point classification decides it: the point just beyond
  must be strictly outside the body, the point just before on or inside it.

A point the body does not give is `unknown` (`measure_unresolved`): the target is not a straight
member (a plate, a polybeam, a curved member), no plane or several answer for an axis end (an
end of faces that meet off the axis, as a cutting tool leaves them; a curved cut), the vertical
line meets no surface of the body, or the classification cannot prove the crossing.

**Recorded ceilings.**

- A point is judged by its distance from the recorded point: an error along a surface, where the
  measured point slides on the surface the recorded one lies on, counts like an error into it.
  The world axes are not judged apart.
- An axis end needs one planar end face, and a surface is read on a vertical line: the corners
  of an end face, the axis of a member at a station and every other measure (a weld leg, a bolt
  distance) have no recorded form yet.
- The uncertainty of the measurement is at least half the contact tolerance (0.25 mm), so under
  a recorded tolerance at or below it a body that meets the value exactly stays `unknown`
  (`indeterminate`): a model that is right is never green under it. Amended 2026-12-26:
  `record-create` therefore refuses `--tolerance-mm` at or below 0.25 mm and names the floor, as
  the calculator refuses a clearance outside its set — a record that cannot pass is not a
  requirement. The floor belongs to the creation alone. A record that is already stored, or
  arrives through the raw door, with such a tolerance still reads and is judged as any record
  is. It is green in one corner only: a recorded size no larger than its own tolerance — under a
  quarter of a millimetre — whose lower edge falls at or below zero, where the near-threshold
  rule keeps the upper edge alone, so a body smaller than the value passes. The floor is judged
  before a replay is looked for, as the derivation is: a retry under the operation id of a
  creation that an earlier binary stored with such a tolerance is refused (`INVALID_ARGUMENT`)
  instead of replayed, and writes nothing either way. The other record kinds keep their
  tolerance.
- The size measure reads the world box of the final evaluated body, so a plane cut, a hole or an
  end treatment that moves no extreme vertex of that axis changes nothing in what it measures.
- `record-create` reads no library: the section size enters as the inputs `h` and `b`, and the
  catalogue is named in `--read-from`.
- A size is stored as the size slice stored it, with its axis and its value and no measure
  attribute, and reads as it did. A point is stored with `bim:record:measure` and
  `bim:record:requiredPointMm`, and no axis.
- Not delivered: the list of a dimension without a basis — the audit of section 15.6 covers
  records, and a dimension with no record is not listed; every other measure.
- The `model` skill (added 2026-12-26) tells the agent to compute with `calc`, to record each
  value it derived, to finish with `check-model` and `check-calculations`, and to treat an
  unreadable dimension as the start of a calculation; its reference
  `skills/beamcraft-model/reference/calc.md` carries captured replies.

### 15.6 The audit of the recorded calculations

Added 2026-12-25 by the next slice of [fork issue axisrow/BeamCraft#858](https://github.com/axisrow/BeamCraft/issues/858).
The calculator verifies a recorded value when the record is created (section 15.5) and, until
this section, never again: a stored value that was no longer what its rule derives was judged as
it lay. `check-calculations` closes that. It is a read command with the options of `check-model`
(section 8.1) and audits the recorded derived requirements of the checked revision — nothing
else.

```text
check-calculations --store ROOT [--revision UUID] [--element UUID] [--offset N] [--limit N]
```

**What it does**, for every derived requirement whose target is in the scope or that the model
does not carry at all, as the derived rule judges them (section 15.5):

1. *Recompute.* The calculator runs the recorded rule over the recorded inputs, as admission did.
   The stored value is the rule's own: no finding, and the record is `recomputed`. It is not: one
   finding `DERIVED_VALUE_STALE` (`fail`) with the rule, the inputs, where they were read from
   and both values, and the record is `stale`. The rule does not answer — it is no longer pinned
   (`rule_unpinned`), or it refuses the recorded inputs or the result now (`rule_refused`), a
   number the standard leaves to the design calculation among them: the same rule token with
   status `unknown`, its message naming what is missing, and the record is `unjudged`. A record
   that cannot be judged is never green and never a wrong red.
2. *Compare with the geometry.* The derived rule (`DERIVED_MISMATCH`) judges each recorded value
   on the target's final evaluated body, with its measures, its tolerances and its `unknown`
   cases unchanged.

No other rule runs: no clash rule, no completeness rule, no connectivity rule, no corner-cut
rule. `PART_CLASH` is the expensive part of `check-model` and says nothing about a calculation;
an agent runs the two commands side by side.

**The reply** has the shape of a `check-model` reply (section 8.1): `outcome`
`calculations_checked`, the checked revision and its manifest digest, the scope (`mode`,
`element`, and `records`: how many derived requirements it holds), `status`,
`contact_tolerance_mm`, `counts` for the two rules, `coverage`, one page of `findings` and
`next_offset`. The coverage places every record of the scope in exactly one bucket —
`recomputed`, `stale` or `unjudged` — and carries the three totals and one row per record: its
id, its target, its bucket and the reason token of an unjudged one. A `DERIVED_VALUE_STALE`
finding names the target and then the record. A `DERIVED_MISMATCH` finding is the derived rule's
own finding, unchanged (section 15.5): it names the target, and the record in its `basis`. Of a
stale size `measured_mm` is the value the rule derives and `required_mm` the stored one; of a
stale point the message names both points and `measured_mm` is their distance. Pagination
affects only the findings page. Exit codes are those of section 8.2, so a red audit is a
completed check and not a refusal: inside an open batch it abandons nothing, and a task script
that carries it is not a refused script. The audit reports and replaces nothing: a record is
model data (section 4.1).

**Recorded ceilings.**

- `record-create` cannot store a stale value: it runs the calculator first. A stale value arises
  when a rule changes under a stored record, or through the raw `commit-revision` door, which
  validates the shape of a record and not its derivation.
- A dimension with no record is not listed: the inventory of an element's dimensions without a
  basis is not delivered.
- A value a rule of a standard derives is recomputed like any other; what its measure reads on
  the body is still an extent along an axis or a point (section 15.5), and no measure reads a
  weld leg or a bolt distance.
