# A15 weld geometry

Status: **implemented slice; the limits are listed at the end.** The attributes are defined in the
[domain vocabulary](../contracts/f10-domain-vocabulary-v0.1.md) section 2.2, the command rules in
[F04](../contracts/f04-model-and-commands-v0.1.md). [A06](a06-welds.md) describes the weld element
and its assembly step.

A weld may have a **line**. The line gives it a solid, a length and a volume, and the view draws it.

```text
beamcraft create-weld ... --size MM|full [--type fillet|square|v|bevel|u|j]
                          [--gap MM] [--root-face MM] [--angle-rad RAD] [--radius MM]
                          [--prepare auto|none] [--path contact|X,Y,Z;X,Y,Z;...]
                          [--all-around true|false] [--contour none|flush|concave|convex]
beamcraft update-weld --store ROOT --target WELD_UUID [--name TEXT] [--type fillet|square|v|bevel|u|j]
                      [--size MM|full] [--gap MM] [--root-face MM] [--angle-rad RAD]
                      [--radius MM] [--prepare auto|none] [--location workshop|site]
                      [--side arrow|other|both] [--path contact|none|X,Y,Z;X,Y,Z;...]
                      [--all-around true|false] [--contour none|flush|concave|convex]
beamcraft welds --store ROOT
```

## Where the code is

| Module | What it does |
|---|---|
| `beamcraft_kernel::joint` | `joint_edges`: the straight lines where two closed bodies meet, and beside each the open sector with one body on each side: the two directions along the surfaces, the direction into the joint and the angle |
| `steel::engine::weld_joint` | `joint_line`: which of those lines the weld takes, joined into runs, with the directions of the cross-section; the user's points as one run |
| `steel::engine::weld_groove` | how a groove lies on a line, the thickness behind it, the depth on each segment and the cross-section |
| `steel::engine::edge_cut` | `groove_cuts`: what a groove weld cuts out of each of its parts |
| `steel::engine::weld` | `solid`: the certified solid along the runs; `scene_element`: the same as a view draws it |
| `steel::model::command` | `CreateWeld`, `UpdateWeld` (`apply` gives the whole patched weld), `WeldLine`, `WeldRun` |
| `steel::layer` | `Weld`, `WeldPath`; `replace_weld` replaces the properties and the line as a whole and removes the old solid |
| `beamcraft_commands::weld` | `create_weld`, `update_weld`, `welds`, `follow_edited_parts`, `regroove` (the cuts of welds made again), `attach_weld_scene` |

## Rules

**Finding the line.** The kernel intersects the surfaces of the two bodies with a tolerance that
absorbs only the rounding of stored meshes (0.01 mm). Parallel flat faces that look at each other
across a fit-up gap of up to 3 mm meet as well, so a stiffener cut with clearance is welded to the
flanges it stands between. The line then lies on the surface that runs on past the joint, and the
weld covers the gap. A flat end that stands on a curved or inclined surface, such as a gusset on a
round tube, touches it on one line at most and leaves a wedge at its edges. While that wedge is at
most 3 mm all along (a rib cut wide of a bend leaves more, and gets no weld at the cut), the end is moved on along its normal until its edges reach the surface, and the lines
there are the outline of the joint: they lie on the surface, on both sides of the plate, up to the
corners the end really has (a corner cut at the foot shortens them). If none of this gives a line,
the search tries once more with the contact tolerance of the model checks (0.5 mm), for parts
modelled with a small overlap. Which sector around a line is open is decided by
the exact point classification.

**Types.** The types are named by the shape of the prepared edges, which ISO 2553 (Europe) and AWS
A2.4 (USA) share, so one stored weld serves both. The two standards differ in how a drawing shows
the weld, not in what the weld is.

| Token | Edges | Parts | Double weld (`--side both`) |
|---|---|---|---|
| `fillet` | none | a corner | fillet on both sides |
| `square` | square, with a root gap | edge to edge or a corner | from both sides |
| `v` | both bevelled | edge to edge | X |
| `bevel` | one bevelled | edge to edge or a corner | K |
| `u` | both round at the root | edge to edge | double U |
| `j` | one round at the root | edge to edge or a corner | double J |

A fillet weld needs a corner: an open sector of 20 to 160 degrees. Parts that meet flush have none,
and the refusal says to use a groove weld. In a corner only the part that stands is prepared, since
the surface of the other runs on; edge to edge a single prepared edge is the one of the secondary
part.

**Penetration.** `--size full` is full penetration (AWS CJP): through the thickness of the joint. A
size in millimetres is the depth of partial penetration (AWS PJP, `s` in ISO 2553). The thickness
is the distance along the face where the parts touch to the joint line on its other side, taken for
each line on its own, so the flanges and the web of a section on a plate each get theirs. Where the
weld takes both lines of a face, each side goes half way. A partial depth never goes past the
material. A line by points off the joint has no thickness, so full penetration is refused there.
The depth of every segment is stored and listed (`depths_mm`).

The groove has a root gap, a root face (full penetration only; a partial weld leaves the rest of
the thickness anyway), an angle (between the edges of `v` and `u`, of the one edge of `bevel` and
`j`) and a root radius (`u` and `j`). A new weld starts with 60 degrees for `v`, 45 for `bevel`, 20
and radius 6 for `u`, 45 and radius 10 for `j`, no gap, and a gap of 2 for `square`. The angles and
radii are those AWS D1.1:2000 details for such grooves; they are starting values, not a check.

The short end of a strip of contact carries no groove weld: its "thickness" would be the length of
the strip, which the welds along the sides already fill.

**Cut edges.** A groove weld cuts the edges of its parts to its groove (`--prepare auto`, the
default; `none` leaves the parts as they are, for edges that are cut already, and the weld keeps
its whole groove, root face included). Each part loses what the weld fills on its side: one cut
record for each segment of the line and each prepared edge, of the shape `groove`, with the weld as
its owner ([A13](a13-fabrications.md), edge cuts). A root gap opens in the part whose edge is
prepared, half in each for `v` and `u`. Parts modelled apart already have a gap, so each is cut only
as far as its own edge stands short of the groove.

- The records belong to the weld. They are written in the revision that makes, edits, follows or
  deletes it, so one undo step takes both back. `update-cut`, `update-chamfer` and `remove-cut`
  refuse them, and a copy or the split-off half of a part does not take them along.
- The line, the thickness and the depth are always found on the parts without the grooves of
  welds. So an edit of a weld does not measure the groove it cut itself.
- A groove that stays where it was keeps its records and their ordinals.
- Two grooves that would meet in one line, as the root of an X, would leave an edge without
  thickness. Where the kernel refuses that, the groove ends 0.02 mm before it.
- Some parts are not cut: the part under a line of more than 40 segments (a round tube), a lofted
  plate, a part that shares its definition with other instances, and an edge the kernel refuses. The
  weld is made all the same. `welds` lists the cut parts (`cut_parts`), and `uncut` is true when a
  weld that should bevel or round an edge has cut neither part (a square groove is not reported); the window says so when the weld is made and in its
  properties. An instance copy of a part with a groove is refused.

**Side.** Each line opens in one direction, away from the inside of the joint. The longest line
gives the `arrow` side; equal lines are told apart by their direction in the main part, so the
choice turns with that part. `other` is the lines that open the opposite way, `both` is the two
together, and `allAround` takes the whole outline.

**Line by points.** One run. A segment that lies on a line of the joint takes its directions;
any other segment stands upright (up is Z, or X on a nearly vertical segment). The side is symbol
data only.

**One weld on a line.** A fillet that would lie on another fillet, or a groove weld on another
groove weld, between the same two
parts, in either order, is refused with `DEPENDENCY_CONFLICT`, on create and on edit: the metal would
be counted and drawn twice. Lying on it means more than 1 mm of one line, within the contact
tolerance, open the same way; so the two sides of a rib, or two pieces one after the other, are
separate welds. A pair a model already has does not hold back an edit of either weld. A weld without
a line has no place to compare.

**Solid.** One prism for each segment, extruded by the kernel with its volume certificate:

- fillet: the triangle between two legs of the weld size, `size² / 2 · sin(angle) · length`;
- groove: the filled groove, its area times the length, going in from the face of the joint. A
  round root is eight straight pieces.

Segments meet as plain butt joins, so the length is exactly the length of the runs. The corners are
rounded to float32, as the mesh stores them, so neighbouring segments share one point. A weld has no
material, so its mass is unknown. The view raises the face and the free ends of a groove weld by
0.05 mm: they lie in the surfaces of the parts, and two faces at one depth tear the picture.

**Edit.** `update-weld` writes one revision and is one undo unit. Unless only the name changes, the
line and the solid are derived again from the parts, so `--path contact` also refreshes a line.
Parts that give no line for the edited weld refuse the edit. The grooves in the parts are cut
again; the assembly never changes.

**Following the parts.** `update-element` on a welded part derives its welds again in the same
revision:

- a line from the contact follows the new contact. When the parts no longer meet, the weld keeps
  its link and loses the line and the solid, and the edit is not refused. It gets them back when
  the parts meet again;
- a line by points travels rigidly with the main part and does not move with the other part. A
  mirror of the main part is `DEPENDENCY_CONFLICT`.

**Conflicts.** A weld with a line reads the shape and the placement of both parts, so a concurrent
move of either conflicts.

## In the window

- **Create.** Weld tool: click the main part, then the secondary part; the weld is made at once.
  The tool starts with All contacts (`--all-around true`): the weld runs
  along every line where the parts meet. Switched off, the Side field chooses the lines. A refusal
  keeps the main part and is told in the status bar.
- **Weld line.** A tool of its own for a joint that is not welded all around: click the two parts,
  then the points of the line one after another, with the same snaps and typed distances as other
  tools; edges are always found. Enter, a right click or the last point again makes the weld, the
  first point closes the line, Backspace takes the last point back. A refusal keeps the points.
- **Type.** The Type field offers the six types; a groove weld then shows Penetration, Full (CJP) or
  Partial (PJP), and only the dimensions its type has. Choosing a groove type fills its usual
  dimensions and turns to one side, since both sides make a double weld. Cut edges is the switch of
  `--prepare`.
- **Edit.** A selected weld shows the same form with its values. Apply sends only the changed
  fields as one `update-weld`. Update line derives an automatic line again.
- **Find.** The properties of a part list its welds.
- **Tab.** In a crowded joint Tab steps through everything under the pointer and Shift+Tab steps
  back. What is offered is outlined and named beside the pointer with the height of its underside
  (`2/5  weld Weld, 6 mm, z 1595`), and a click selects it. A part the
  view cuts open is offered by its section. The tools whose click takes a part, the weld tool among
  them, offer the parts under the pointer the same way.
- **Select.** Select welds and Select bolts switch each kind off on its own: a click and Tab then
  reach what lies behind. The engine has one kind for both, so the window tells them apart by the
  weld listing.

The worker carries both requests and a listing of the welds with its revision; the form is refilled
when the revision changes.

## Limits

- No flare, plug, spot or seam welds, no backing, no intermittent welds, no mitred corners, no drawing symbols.
- Plane cuts, hole edits and grid moves do not derive the welds again; `update-weld --path contact`
  does.
- A weld is not copied with its parts, and one command edits one weld.
- No weld quantity enters a BOM.

## Tests

`crates/kernel/src/joint.rs`, `crates/steel/src/engine/weld_joint.rs`, `weld_groove.rs` and `weld.rs` (geometry against
analytic values), `crates/steel/tests/layer_authored.rs` (stored records), and
`apps/beamcraft-cli/tests/welds.rs`, `weld_grooves.rs` and `bolt_groups_view.rs` (commands, undo,
replay, moves, the volume the parts lose against the volume of the weld, the view snapshot).

Provenance: the geometry rules are our own, from the public definitions of a fillet and of
the groove shapes; the starting angles and radii are single values read from the public copy of AWS
D1.1:2000 (law.resource.org), no table is copied; the symbol fields follow the common ISO 2553 symbol structure without quoting its text. No
external product material was used.
