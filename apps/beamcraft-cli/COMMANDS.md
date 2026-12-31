# BeamCraft CLI command reference

Generated from `src/registry.rs`; do not edit. Regenerate it with
`BEAMCRAFT_BLESS=1 cargo test -p beamcraft-cli --test cli registry::the_reference_is_current`.

A command is `beamcraft COMMAND --option VALUE ...`; an option may also be written
`--option=VALUE`, which every transport expands into the same pair before it parses.
In a usage line an option written bare is
required, `[--option VALUE]` is optional, and `(--a X | --b Y)` means exactly one of them is
required. A rule that links optional options (for example `--width` with `--length`) is in
the family help, `beamcraft --help`, and in the refusal. `read` commands change nothing
persistent; `write` commands change the store, the settings, a library or an output file.
A usage line that ends in `[--timeout-ms MS] [--cancel-after-ms MS]` takes a control:
`--timeout-ms` is the budget of each layer-engine operation the command runs (1..120000,
60000 by default) and `--cancel-after-ms` the delay after which they are cancelled
(0..120000). A command that runs no such operation is not bounded by them.

## blobs

### put-blob

write.

```text
put-blob --store ROOT --file FILE [--timeout-ms U64] [--cancel-after-ms U64]
```

### verify-blob

read.

```text
verify-blob --store ROOT --digest SHA256 [--timeout-ms U64] [--cancel-after-ms U64]
```

## revision

### commit-revision

write.

```text
commit-revision --store ROOT --project-id UUID --workspace-id UUID --revision-id UUID --op-id UUID
    --generation U64 --base none|UUID --schema SHA256 --root-layer TEXT
    --layers ROLE:NAME:SHA256,... [--timeout-ms U64] [--cancel-after-ms U64]
```

### open-revision

read.

```text
open-revision --store ROOT [--timeout-ms U64] [--cancel-after-ms U64]
```

### recover-revision

write.

```text
recover-revision --store ROOT --min-age-secs U64 [--timeout-ms U64] [--cancel-after-ms U64]
```

### inspect-revision-outcome

read.

```text
inspect-revision-outcome --store ROOT --op-id UUID [--timeout-ms U64] [--cancel-after-ms U64]
```

## plate

### create-plate

write.

```text
create-plate --store ROOT --thickness MM [--width MM] [--length MM]
    [--contour X,Y[,Z];X,Y[,Z];...] [--normalize-winding true|false]
    [--thickness-side top|middle|bottom] [--corners V=SHAPE[:DIMENSIONS][@DZ1,DZ2];...]
    [--name TEXT] [--class INT32] [--plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ] [--translation X,Y,Z]
    [--orientation-xyzw X,Y,Z,W] [--origin-at-grid GRID:LABEL,LABEL] [--z MM] [--level UUID]
    [--offset MM] [--material-digest SHA256] [--material TEXT] [--hole-rect X,Y,W,H;X,Y,W,H;...]
    [--hole-round X,Y,D;X,Y,D;...] [--hole-segments N] [--new-id UUID] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### create-lofted-plate

write.

```text
create-lofted-plate --store ROOT --start X,Y,Z;X,Y,Z;... --end X,Y,Z;X,Y,Z;... [--name TEXT]
    [--class INT32] [--translation X,Y,Z] [--orientation-xyzw X,Y,Z,W] [--material-digest SHA256]
    [--new-id UUID] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### inspect-lofted-plates

read.

```text
inspect-lofted-plates --store ROOT [--timeout-ms MS] [--cancel-after-ms MS]
```

### add-hole

write.

```text
add-hole --store ROOT --id UUID (--polygon X,Y;X,Y;... | --hole-rect X,Y,W,H | --hole-round X,Y,D)
    [--axis-point X,Y,Z] [--axis-direction X,Y,Z] [--diameter MM] [--from MM] [--to MM]
    [--operation-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-hole

write.

```text
update-hole --store ROOT --id UUID --operation-id UUID
    (--polygon X,Y;X,Y;... | --hole-rect X,Y,W,H | --hole-round X,Y,D) [--axis-point X,Y,Z]
    [--axis-direction X,Y,Z] [--diameter MM] [--from MM] [--to MM] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### remove-hole

write.

```text
remove-hole --store ROOT --id UUID --operation-id UUID [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### inspect-elements

read.

```text
inspect-elements --store ROOT [--element UUID] [--offset N] [--limit N] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

## definitions

### define-material

write.

```text
define-material --store ROOT [--density N] [--grade TEXT] [--standard TEXT] [--name TEXT]
    [--library FILE] [--environment FILE] [--designation TEXT] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### define-profile

write.

```text
define-profile --store ROOT [--width MM] [--height MM]
    [--family i_shape|channel|tapered_i|tapered_c|angle|rhs|chs|lipped_c|plain_c|lipped_z|omega|custom]
    [--h MM] [--b MM] [--tw MM] [--tf MM] [--t MM] [--r MM] [--r1 MM] [--c MM] [--d MM] [--s MM]
    [--k N] [--outer X,Y;X,Y;...] [--cavity X,Y;...|X,Y;...] [--library FILE] [--environment FILE]
    [--user-library FILE] [--designation TEXT] [--standard TEXT] [--area-mm2 N]
    [--mass-per-meter-kg N] [--surface-per-meter-m2 N] [--name TEXT] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### define-fastener

write.

```text
define-fastener --store ROOT --fastener-library FILE --designation TEXT [--name TEXT]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### definitions

read.

```text
definitions --store ROOT [--name TEXT] [--offset N] [--limit N] [--used-by-offset N]
    [--used-by-limit N] [--timeout-ms MS] [--cancel-after-ms MS]
```

## library

### list-library

read.

```text
list-library (--library FILE | --environment FILE | --fastener-library FILE | --project ROOT)
    [--user-library FILE] [--family TEXT] [--filter TEXT] [--offset N] [--limit N]
    [--shadow-offset N] [--namespace profile|fastener|material|all] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### show-library

read.

```text
show-library --designation TEXT
    (--library FILE | --environment FILE | --fastener-library FILE | --project ROOT)
    [--user-library FILE] [--namespace profile|fastener|material] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### add-library

write.

```text
add-library --library FILE --designation TEXT [--library-id TEXT] [--title TEXT] [--width MM]
    [--height MM]
    [--family i_shape|channel|tapered_i|tapered_c|angle|rhs|chs|lipped_c|plain_c|lipped_z|omega|custom]
    [--h MM] [--b MM] [--tw MM] [--tf MM] [--t MM] [--r MM] [--r1 MM] [--c MM] [--d MM] [--s MM]
    [--k N] [--outer X,Y;X,Y;...] [--cavity X,Y;X,Y;...|X,Y;X,Y;...] [--standard TEXT]
    [--area-mm2 N] [--mass-per-meter-kg N] [--surface-per-meter-m2 N] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

## member

### create-member

write.

```text
create-member --store ROOT (--profile-digest SHA256 | --profile TEXT)
    (--start X,Y,Z | --start-at-grid GRID:LABEL,LABEL)
    (--end X,Y,Z | --end-at-grid GRID:LABEL,LABEL) [--kind beam|column] [--axis-lock none|x|y|z]
    [--roll RAD] [--material-digest SHA256] [--material TEXT] [--name TEXT] [--class INT32]
    [--plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ] [--translation X,Y,Z] [--orientation-xyzw X,Y,Z,W]
    [--z MM] [--level UUID] [--offset MM] [--section-plane left|centre|right]
    [--section-plane-offset MM] [--section-depth front|centre|back] [--section-depth-offset MM]
    [--start-offset MM] [--end-offset MM] [--new-id UUID] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### create-polybeam

write.

```text
create-polybeam --store ROOT --points X,Y,Z;X,Y,Z;... (--profile-digest SHA256 | --profile TEXT)
    [--kind beam|column] [--material-digest SHA256] [--material TEXT] [--name TEXT]
    [--class INT32] [--translation X,Y,Z] [--orientation-xyzw X,Y,Z,W] [--new-id UUID]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### create-curved-beam

write.

```text
create-curved-beam --store ROOT (--profile-digest SHA256 | --profile TEXT)
    [--points X,Y,Z;X,Y,Z;...] [--start X,Y,Z] [--end X,Y,Z] [--radius MM] [--normal X,Y,Z]
    [--kind beam|column] [--material-digest SHA256] [--material TEXT] [--name TEXT]
    [--class INT32] [--translation X,Y,Z] [--orientation-xyzw X,Y,Z,W] [--new-id UUID]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## work_plane

### work-plane

read.

```text
work-plane
    (--plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ | --parallel xy|xz|yz | --points OX,OY,OZ,PX,PY,PZ,QX,QY,QZ | --vertical AX,AY,AZ,BX,BY,BZ | --store ROOT)
    [--offset MM] [--origin X,Y,Z] [--direction X,Y,Z] [--timeout-ms MS] [--cancel-after-ms MS]
```

### resolve-construction-point

read.

```text
resolve-construction-point --reference X,Y,Z (--toward X,Y,Z | --origin X,Y,Z) [--direction X,Y,Z]
    [--distance MM] [--ortho true|false] [--plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

## edit

### update-element

write.

```text
update-element --store ROOT --id UUID [--name TEXT] [--class INT32] [--profile-digest SHA256]
    [--profile TEXT] [--material-digest SHA256|none] [--thickness MM]
    [--thickness-side top|middle|bottom] [--corners V=SHAPE[:DIMENSIONS][@DZ1,DZ2];...|none]
    [--contour X,Y[,Z];X,Y[,Z];...] [--axis-point X,Y,Z;X,Y,Z;...] [--roll RAD]
    [--section-plane left|centre|right] [--section-plane-offset MM]
    [--section-depth front|centre|back] [--section-depth-offset MM] [--start-offset MM]
    [--end-offset MM] [--translation X,Y,Z] [--orientation-xyzw X,Y,Z,W|none] [--level UUID|none]
    [--rotate-about X,Y,Z] [--rotate-axis X,Y,Z] [--rotate-angle RAD] [--mirror-point X,Y,Z]
    [--mirror-normal X,Y,Z] [--move-from X,Y,Z] [--move-to X,Y,Z] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### move-plate-vertex

write.

```text
move-plate-vertex --store ROOT --id UUID --vertex N --to X,Y [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### move-plate-edge

write.

```text
move-plate-edge --store ROOT --id UUID --edge N --delta DX,DY [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### insert-plate-vertex

write.

```text
insert-plate-vertex --store ROOT --id UUID --edge N --point X,Y [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### delete-plate-vertex

write.

```text
delete-plate-vertex --store ROOT --id UUID --vertex N [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### set-plate-corner

write.

```text
set-plate-corner --store ROOT --id UUID --vertex N --corner SHAPE[:DIMENSIONS][@DZ1,DZ2]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### cut-by-plane

write.

```text
cut-by-plane --store ROOT --id UUID --operation-id UUID --point X,Y,Z --normal X,Y,Z
    --keep positive|negative [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-cut

write.

```text
update-cut --store ROOT --id UUID --operation-id UUID --point X,Y,Z --normal X,Y,Z
    --keep positive|negative [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### remove-cut

write.

```text
remove-cut --store ROOT --id UUID --operation-id UUID [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### cut-by-line

write.

```text
cut-by-line --store ROOT --id UUID --operation-id UUID --point-a X,Y,Z --point-b X,Y,Z
    --axis X,Y,Z --keep positive|negative [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### cut-by-polygon

write.

```text
cut-by-polygon --store ROOT --id UUID --operation-id UUID --polygon X,Y;X,Y;...
    [--axis-point U,V,W] [--axis-direction X,Y,Z] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### cut-by-part

write.

```text
cut-by-part --store ROOT --id UUID --operation-id UUID --tool UUID [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### fit-end-to-part

write.

```text
fit-end-to-part --store ROOT --id UUID --operation-id UUID --tool UUID [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### fit-end-to-line

write.

```text
fit-end-to-line --store ROOT --id UUID --operation-id UUID --point-a X,Y,Z --point-b X,Y,Z
    --axis X,Y,Z [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### chamfer-part

write.

```text
chamfer-part --store ROOT --id UUID --operation-id UUID --vertex-index N --first-distance MM
    --second-distance MM [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### chamfer-edge

write.

```text
chamfer-edge --store ROOT --id UUID --operation-id UUID --from X,Y,Z --to X,Y,Z --distance-x MM
    [--distance-y MM] [--shape straight|round|hollow|square] [--face X,Y,Z]
    [--from-end full|straight|bevelled] [--from-end-length MM] [--to-end full|straight|bevelled]
    [--to-end-length MM] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-chamfer

write.

```text
update-chamfer --store ROOT --id UUID --operation-id UUID --from X,Y,Z --to X,Y,Z --distance-x MM
    [--distance-y MM] [--shape straight|round|hollow|square] [--face X,Y,Z]
    [--from-end full|straight|bevelled] [--from-end-length MM] [--to-end full|straight|bevelled]
    [--to-end-length MM] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### split-part

write.

```text
split-part --store ROOT --id UUID --new-id UUID --new-name TEXT --operation-id UUID --point X,Y,Z
    --normal X,Y,Z --keep positive|negative [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### combine-parts

write.

```text
combine-parts --store ROOT --survivor UUID --consumed UUID --operation-id UUID [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### bend-plate

write.

```text
bend-plate --store ROOT --id UUID --operation-id UUID --kind fold|roll --point-a X,Y,Z
    --point-b X,Y,Z --radius MM [--radius-b MM] [--angle-rad RAD] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### cut-by-pass

write.

```text
cut-by-pass --store ROOT --id UUID --operation-id UUID --point X,Y,Z --direction X,Y,Z --depth MM
    --diameter MM [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## delete

### delete-element

write.

```text
delete-element --store ROOT --id UUID [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## copy

### copy-element

write.

```text
copy-element --store ROOT --id UUID[,UUID...] [--name TEXT] [--offset X,Y,Z] [--copy-from X,Y,Z]
    [--copy-to X,Y,Z] [--rotate-about X,Y,Z] [--rotate-axis X,Y,Z] [--rotate-angle RAD]
    [--mirror-point X,Y,Z] [--mirror-normal X,Y,Z] [--new-id UUID[,UUID...]]
    [--new-axis-ids UUID,UUID,...] [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### copy-instance

write.

```text
copy-instance --store ROOT --id UUID [--name TEXT] [--offset X,Y,Z] [--new-id UUID] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### transform-elements

write.

```text
transform-elements --store ROOT --id UUID[,UUID...] [--move-from X,Y,Z] [--move-to X,Y,Z]
    [--rotate-about X,Y,Z] [--rotate-axis X,Y,Z] [--rotate-angle RAD] [--mirror-point X,Y,Z]
    [--mirror-normal X,Y,Z] [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### array-linear

write.

```text
array-linear --store ROOT --id UUID[,UUID...] --direction X,Y,Z --distances MM|N*MM,...
    [--name TEXT] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### array-polar

write.

```text
array-polar --store ROOT --id UUID --count N --point X,Y,Z --axis X,Y,Z --angle RAD [--name TEXT]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## workspace

### create-workspace

write.

```text
create-workspace --store ROOT --workspace-dir DIR [--workspace-id UUID] [--user-id UUID]
    [--revision-id UUID] [--op-id UUID] [--scope-code CODE] [--scope-section CODE]
    [--scope-zone CODE] [--scope-shared true|false] [--timeout-ms MS] [--cancel-after-ms MS]
```

### inspect-workspace

read.

```text
inspect-workspace --store ROOT --workspace-dir DIR [--timeout-ms MS] [--cancel-after-ms MS]
```

### publish-workspace

write.

```text
publish-workspace --store ROOT --workspace-dir DIR [--timeout-ms MS] [--cancel-after-ms MS]
```

### resolve-workspace

write.

```text
resolve-workspace --workspace-dir DIR --op-id UUID --discard UUID --expected-draft UUID
    [--actor-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### undo-revision

write.

```text
undo-revision --store ROOT [--revision-id UUID] [--op-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### redo-revision

write.

```text
redo-revision --store ROOT [--revision-id UUID] [--op-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### undo-workspace

write.

```text
undo-workspace --workspace-dir DIR [--revision-id UUID] [--op-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### redo-workspace

write.

```text
redo-workspace --workspace-dir DIR [--revision-id UUID] [--op-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### inspect-workspace-history

read.

```text
inspect-workspace-history --workspace-dir DIR [--timeout-ms MS] [--cancel-after-ms MS]
```

## rebase

### rebase-workspace

write.

```text
rebase-workspace --store ROOT --workspace-dir DIR --op-id UUID --expected-head UUID
    --expected-draft UUID [--actor-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### compensate-workspace

write.

```text
compensate-workspace --store ROOT --workspace-dir DIR --target-revision UUID --op-id UUID
    --expected-head UUID [--actor-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## reference

### attach-reference

write.

```text
attach-reference --store ROOT --source FILE [--name TEXT] [--translation X,Y,Z]
    [--rotation-z-deg DEG] [--new-id UUID] [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### move-reference

write.

```text
move-reference --store ROOT --id UUID [--translation X,Y,Z] [--rotation-z-deg DEG] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-reference

write.

```text
update-reference --store ROOT --id UUID --source FILE [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### correct-reference-units

write.

```text
correct-reference-units --store ROOT --id UUID [--meters-per-unit F] [--up-axis Y|Z]
    [--clear true] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### write-reference

read.

```text
write-reference --store ROOT --id UUID (--target source | --prim /DefaultPrim/Path)
    [--attribute NAME] [--timeout-ms MS] [--cancel-after-ms MS]
```

### inspect-reference

read.

```text
inspect-reference --store ROOT [--timeout-ms MS] [--cancel-after-ms MS]
```

### measure-reference

read.

```text
measure-reference --store ROOT [--id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## assembly

### create-assembly

write.

```text
create-assembly --store ROOT --name TEXT [--new-id UUID] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### attach-to-assembly

write.

```text
attach-to-assembly --store ROOT --id UUID --assembly-id UUID [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### detach-from-assembly

write.

```text
detach-from-assembly --store ROOT --id UUID [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### set-main-part

write.

```text
set-main-part --store ROOT --id UUID --assembly-id UUID [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### rename-assembly

write.

```text
rename-assembly --store ROOT --id UUID --name TEXT [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### set-assembly-series

write.

```text
set-assembly-series --store ROOT --id UUID --series PREFIX:START [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### explode-assembly

write.

```text
explode-assembly --store ROOT --id UUID [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### assemblies

read.

```text
assemblies --store ROOT [--offset N] [--limit N] [--timeout-ms MS] [--cancel-after-ms MS]
```

## weld

### create-weld

write.

```text
create-weld --store ROOT --name TEXT --main UUID --secondary UUID --size MM|full
    --location workshop|site --side arrow|other|both [--assemble auto|off]
    [--type fillet|square|v|bevel|u|j] [--gap MM] [--root-face MM] [--angle-rad RAD] [--radius MM]
    [--prepare auto|none] [--path contact|X,Y,Z;X,Y,Z;...] [--all-around true|false]
    [--contour none|flush|concave|convex] [--new-id UUID] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### update-weld

write.

```text
update-weld --store ROOT --target UUID [--name TEXT] [--type fillet|square|v|bevel|u|j]
    [--size MM|full] [--gap MM] [--root-face MM] [--angle-rad RAD] [--radius MM]
    [--prepare auto|none] [--location workshop|site] [--side arrow|other|both]
    [--path contact|none|X,Y,Z;X,Y,Z;...] [--all-around true|false]
    [--contour none|flush|concave|convex] [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### welds

read.

```text
welds --store ROOT [--offset N] [--limit N] [--timeout-ms MS] [--cancel-after-ms MS]
```

## bolt

### create-bolt-group

write.

```text
create-bolt-group --store ROOT --name TEXT --parts UUID[,UUID...] --point1 X,Y,Z --point2 X,Y,Z
    --plane-normal X,Y,Z --offset-start MM
    (--fastener-digest SHA256 | --designation TEXT | --hole-diameter MM) [--fastener-library FILE]
    [--rotation-deg DEG] [--on-plane MM] [--depth MM] [--cut-depth MM|auto] [--spacings MM,MM,...]
    [--row-spacings MM,MM,...|none] [--count N] [--pitch MM] [--offset-end MM]
    [--washer-under-head true|false] [--washer-under-nut true|false] [--length-mode auto|fixed]
    [--length MM] [--hole-mode generate|only|none] [--hole-clearance MM]
    [--hole-type round|slotted] [--slot-length MM] [--slot-axis x|y] [--new-id UUID]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-bolt-group

write.

```text
update-bolt-group --store ROOT --target UUID [--name TEXT] [--parts UUID[,UUID...]]
    [--fastener-library FILE] [--fastener-digest SHA256] [--designation TEXT] [--point1 X,Y,Z]
    [--point2 X,Y,Z] [--plane-normal X,Y,Z] [--rotation-deg DEG] [--on-plane MM] [--depth MM]
    [--cut-depth MM|auto] [--offset-start MM] [--spacings MM,MM,...]
    [--row-spacings MM,MM,...|none] [--count N] [--pitch MM] [--offset-end MM]
    [--washer-under-head true|false] [--washer-under-nut true|false] [--length-mode auto|fixed]
    [--length MM] [--hole-mode generate|only|none] [--hole-clearance MM] [--hole-diameter MM]
    [--hole-type round|slotted] [--slot-length MM] [--slot-axis x|y] [--repin true] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### preview-end-plate

read.

```text
preview-end-plate --store ROOT --target UUID --extension-above MM --extension-below MM
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-end-plate

write.

```text
update-end-plate --store ROOT --target UUID --extension-above MM --extension-below MM
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### bolts

read.

```text
bolts --store ROOT [--offset N] [--limit N] [--timeout-ms MS] [--cancel-after-ms MS]
```

### fastener-geometry

read.

```text
fastener-geometry --fastener-library FILE --designation TEXT --length MM [--count N]
    [--density KG_M3] [--washer-under-head true|false] [--washer-under-nut true|false]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

## level

### create-level

write.

```text
create-level --store ROOT --name TEXT --elevation MM [--new-id UUID] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### create-levels

write.

```text
create-levels --store ROOT --elevations EXPR [--names TEXT] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### update-level

write.

```text
update-level --store ROOT --id UUID [--name TEXT] [--elevation MM] [--move-elements true|false]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### levels

read.

```text
levels --store ROOT [--offset N] [--limit N] [--timeout-ms MS] [--cancel-after-ms MS]
```

## coordination

### set-project-metadata

write.

```text
set-project-metadata --store ROOT [--code CODE] [--name TEXT] [--organization TEXT] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### define-section

write.

```text
define-section --store ROOT --code CODE --module TOKENS [--section-id UUID] [--label TEXT]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### define-zone

write.

```text
define-zone --store ROOT --code CODE [--zone-id UUID] [--label TEXT] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### show-project

read.

```text
show-project --store ROOT [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### connect-project

write.

```text
connect-project --store ROOT --source-store ROOT --source-project UUID --source-revision UUID
    --label TEXT --project-id UUID --workspace-id UUID [--scope whole|CODE] [--connection-id UUID]
    [--translation X,Y,Z] [--orientation X,Y,Z,W] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-connection

write.

```text
update-connection --store ROOT --connection UUID --expected-revision UUID --source-store ROOT
    --source-project UUID --source-revision UUID [--scope whole|CODE] [--label TEXT]
    [--translation X,Y,Z] [--orientation X,Y,Z,W] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### remove-connection

write.

```text
remove-connection --store ROOT --connection UUID [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### resolve-connection

read.

```text
resolve-connection --store ROOT --connection UUID [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

## attribute

### attribute-define

write.

```text
attribute-define --store ROOT --name TEXT --type text|number|integer|boolean|choice [--unit TEXT]
    [--options A,B,C] [--set TEXT] [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### attribute-undefine

write.

```text
attribute-undefine --store ROOT --name TEXT [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### attribute-set

write.

```text
attribute-set --store ROOT --element UUID --name TEXT --value TEXT [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### attribute-clear

write.

```text
attribute-clear --store ROOT --element UUID --name TEXT [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### attribute-get

read.

```text
attribute-get --store ROOT --element UUID [--timeout-ms MS] [--cancel-after-ms MS]
```

### attributes

read.

```text
attributes --store ROOT [--timeout-ms MS] [--cancel-after-ms MS]
```

## filters

### query-elements

read.

```text
query-elements --store ROOT --rule FILE [--limit N] [--after UUID] [--expected-model SHA256|none]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

## grid

### create-grid

write.

```text
create-grid --store ROOT --name TEXT [--new-id UUID] [--origin X,Y] [--rotation DEG]
    [--u-expression TEXT] [--u-labels TEXT] [--u-scheme numeric|alpha] [--u-label-start TEXT]
    [--u-label-step N] [--u-label-order ascending|descending] [--u-axis-ids UUID,UUID,...]
    [--u-span MM,MM] [--u-from X,Y] [--u-to X,Y] [--u-label TEXT] [--u-axis-id UUID]
    [--v-expression TEXT] [--v-labels TEXT] [--v-scheme numeric|alpha] [--v-label-start TEXT]
    [--v-label-step N] [--v-label-order ascending|descending] [--v-axis-ids UUID,UUID,...]
    [--v-span MM,MM] [--v-from X,Y] [--v-to X,Y] [--v-label TEXT] [--v-axis-id UUID]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-grid

write.

```text
update-grid --store ROOT --id UUID [--name TEXT] [--origin X,Y] [--rotation DEG]
    [--fit-spans true|false] [--u-expression TEXT] [--u-labels TEXT]
    [--u-new-axis-ids UUID,UUID,...] [--u-span MM,MM] [--v-expression TEXT] [--v-labels TEXT]
    [--v-new-axis-ids UUID,UUID,...] [--v-span MM,MM] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### list-grids

read.

```text
list-grids --store ROOT [--connection UUID] [--offset N] [--limit N] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### resolve-grid-point

read.

```text
resolve-grid-point --store ROOT --grid UUID|TEXT|CONN:UUID --labels U,V [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### resolve-grid-plane

read.

```text
resolve-grid-plane --store ROOT --grid UUID|TEXT --label TEXT [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### draw-grid-line

write.

```text
draw-grid-line --store ROOT --id UUID --family u|v --label TEXT --from X,Y --to X,Y
    [--new-axis-id UUID] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### reshape-grid-line

write.

```text
reshape-grid-line --store ROOT --id UUID --axis-id UUID --from X,Y --to X,Y [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### remove-grid-line

write.

```text
remove-grid-line --store ROOT --id UUID --axis-id UUID [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### relabel-grid-line

write.

```text
relabel-grid-line --store ROOT --id UUID [--axis-id UUID] [--label TEXT] [--family u|v]
    [--labels TEXT] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### bind-grid

write.

```text
bind-grid --store ROOT --id UUID --grid UUID [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### unbind-grid

write.

```text
unbind-grid --store ROOT --id UUID [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## construction

### create-construction

write.

```text
create-construction --store ROOT --name TEXT --kind point|line|circle|plane --a X,Y,Z [--b X,Y,Z]
    [--radius MM] [--new-id UUID] [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### list-construction

read.

```text
list-construction --store ROOT [--timeout-ms MS] [--cancel-after-ms MS]
```

## export

### export-ifc

write.

```text
export-ifc --store ROOT --out FILE [--revision UUID] [--project-name TEXT] [--schema IFC4]
    [--format step] [--report FILE] [--strict] [--overwrite]
```

### ifc-guid

read.

```text
ifc-guid (--id UUID | --decode GLOBALID)
```

## ifc

### ifc-inspect

read.

```text
ifc-inspect --source FILE
```

### ifc-shapes

read.

```text
ifc-shapes --source FILE
```

### ifc-convert

write.

```text
ifc-convert --source FILE --output FILE [--overwrite]
```

### import-ifc

write.

```text
import-ifc --source FILE [--store ROOT] [--parent DIR] [--name TEXT] [--library FILE]
    [--environment FILE] [--user-library FILE] [--config-dir DIR] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

## import

### import-elements

write.

```text
import-elements --file FILE --store ROOT [--op-id UUID] [--revision-id UUID] [--actor-id UUID]
    [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## numbering

### preview-numbering

read.

```text
preview-numbering --store ROOT [--plate-series PREFIX:START] [--beam-series PREFIX:START]
    [--column-series PREFIX:START] [--assembly-series PREFIX:START] [--tolerance MM]
    [--compare-name true|false] [--compare-holes true|false] [--previous SHA256] [--offset N]
    [--limit N] [--timeout-ms MS] [--cancel-after-ms MS]
```

### approve-numbering

write.

```text
approve-numbering --store ROOT --preview-token SHA256 [--plate-series PREFIX:START]
    [--beam-series PREFIX:START] [--column-series PREFIX:START] [--assembly-series PREFIX:START]
    [--tolerance MM] [--compare-name true|false] [--compare-holes true|false] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### inspect-numbering

read.

```text
inspect-numbering --store ROOT [--offset N] [--limit N] [--timeout-ms MS] [--cancel-after-ms MS]
```

## changeset

### create-changeset

write.

```text
create-changeset --store ROOT --workspace-dir DIR [--changeset-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### inspect-changeset

read.

```text
inspect-changeset --workspace-dir DIR --changeset SHA256 [--timeout-ms MS] [--cancel-after-ms MS]
```

### apply-changeset

write.

```text
apply-changeset --store ROOT --workspace-dir DIR --changeset SHA256 --actor-id UUID
    [--timeout-ms MS] [--cancel-after-ms MS]
```

## coordinator

### serve-coordinator

write.

```text
serve-coordinator --store ROOT --workspaces-root DIR --client ACTOR_UUID:TOKEN_FILE [--port N]
    [--max-requests N]
```

### publish-changeset

write.

```text
publish-changeset --address IP:PORT --token-file FILE --workspace NAME --changeset SHA256
    --expected-head UUID
```

### coordinator-compensate

write.

```text
coordinator-compensate --address IP:PORT --token-file FILE --workspace NAME --op-id UUID
    --target-revision UUID --expected-head UUID
```

### coordinator-rebase

write.

```text
coordinator-rebase --address IP:PORT --token-file FILE --workspace NAME --op-id UUID
    --expected-head UUID --expected-draft UUID
```

### inspect-coordinator-head

read.

```text
inspect-coordinator-head --address IP:PORT --token-file FILE
```

## views

### list-views

read.

```text
list-views --file FILE [--store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### save-view

write.

```text
save-view --file FILE [--name TEXT] [--new-id UUID] [--author TEXT] [--comment TEXT]
    [--store ROOT] [--target X,Y,Z] [--yaw RAD] [--pitch RAD] [--parallel xy|xz|yz] [--offset MM]
    [--plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ] [--two-points X,Y,Z;X,Y,Z]
    [--work-plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ] [--three-points X,Y,Z;X,Y,Z;X,Y,Z] [--grid SELECTOR]
    [--axis LABEL|ID] [--u-axes none|first|last|all] [--v-axes none|first|last|all]
    [--u-prefix TEXT] [--v-prefix TEXT] [--level NAME|ID] [--levels first|last|all] [--element ID]
    [--assembly ID] [--side front|back|top|bottom|end|3d|four] [--ray-origin X,Y,Z]
    [--ray-direction X,Y,Z] [--edge X,Y,Z;X,Y,Z] [--projection orthographic|perspective]
    [--span MM] [--depth none|ABOVE,BELOW] [--beyond cut|transparent] [--rotation Z_DEG,X_DEG]
    [--render-mode wireframe|transparent|grey|shaded|selected] [--grids true|false]
    [--hidden-kinds none|KIND,...] [--work-area none|MM,MM,MM,MM,MM,MM] [--color default|R,G,B]
    [--opacity 0..1] [--representation full|simplified] [--colour-set none|NAME] [--folder PATH]
    [--favorite true|false] [--default true|false] [--copy-from VIEW] [--overrides none|SPEC;...]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### update-view

write.

```text
update-view --file FILE --view ID|NAME [--name TEXT] [--store ROOT] [--target X,Y,Z] [--yaw RAD]
    [--pitch RAD] [--parallel xy|xz|yz] [--offset MM] [--plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ]
    [--two-points X,Y,Z;X,Y,Z] [--work-plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ]
    [--three-points X,Y,Z;X,Y,Z;X,Y,Z] [--grid SELECTOR] [--axis LABEL|ID] [--level NAME|ID]
    [--element ID] [--assembly ID] [--side front|back|top|bottom|end|3d] [--ray-origin X,Y,Z]
    [--ray-direction X,Y,Z] [--edge X,Y,Z;X,Y,Z] [--projection orthographic|perspective]
    [--span MM] [--depth none|ABOVE,BELOW] [--beyond cut|transparent] [--rotation Z_DEG,X_DEG]
    [--render-mode wireframe|transparent|grey|shaded|selected] [--grids true|false]
    [--hidden-kinds none|KIND,...] [--work-area none|MM,MM,MM,MM,MM,MM] [--color default|R,G,B]
    [--opacity 0..1] [--representation full|simplified] [--colour-set none|NAME] [--folder PATH]
    [--favorite true|false] [--default true|false] [--copy-from VIEW] [--overrides none|SPEC;...]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### remove-view

write.

```text
remove-view --file FILE --view ID|NAME [--store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### apply-view

read.

```text
apply-view --file FILE --view ID|NAME [--store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### list-view-filters

read.

```text
list-view-filters --file FILE [--store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### save-view-filter

write.

```text
save-view-filter --file FILE --name TEXT [--store ROOT] [--rename-from NAME] [--match all|any]
    [--conditions none|ROW;...] [--timeout-ms MS] [--cancel-after-ms MS]
```

### remove-view-filter

write.

```text
remove-view-filter --file FILE --name NAME [--store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### rename-view-folder

write.

```text
rename-view-folder --file FILE --from PATH --to PATH [--store ROOT] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### remove-view-folder

write.

```text
remove-view-folder --file FILE --name PATH [--store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### define-preset

write.

```text
define-preset --file FILE --name TEXT [--store ROOT] [--hidden-kinds none|KIND,...]
    [--depth none|ABOVE,BELOW] [--representation full|simplified] [--colour-set none|NAME]
    [--grids true|false] [--overrides none|SPEC;...] [--timeout-ms MS] [--cancel-after-ms MS]
```

### list-presets

read.

```text
list-presets --file FILE [--store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### remove-preset

write.

```text
remove-preset --file FILE --name TEXT [--store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### apply-preset

write.

```text
apply-preset --file FILE --views-file FILE --preset NAME --view ID|NAME [--store ROOT]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

## annotation

### annotation-create

write.

```text
annotation-create --store ROOT --name TEXT --kind dimension|mark|leader --new-id UUID
    [--from FEATURE_ID] [--to FEATURE_ID] [--anchor FEATURE_ID] [--attribute TEXT] [--text TEXT]
    [--end X,Y,Z] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### annotation-list

read.

```text
annotation-list --store ROOT [--timeout-ms MS] [--cancel-after-ms MS]
```

## calc

### calc

read.

```text
calc [--rule ID] [--input NAME=NUMBER|X,Y,Z|TOKEN] [--store ROOT] [--profile NAME]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

## record

### record-create

write.

```text
record-create --store ROOT --name TEXT
    --kind end_plate_v1|base_plate_v1|rib_v1|end_plate_sides_v1|joint_intent|gap_requirement|corner_cut|derived_requirement|review_note|missing_input|review_status
    --new-id UUID [--scope UUID,UUID,...] [--connection UUID:WELD|CONTACT:UUID] [--gap-a UUID]
    [--gap-b UUID] [--gap-min MM] [--gap-max MM] [--gap-tolerance MM] [--target UUID]
    [--neighbours UUID,UUID] [--required-mm MM|X,Y,Z] [--tolerance-mm MM] [--upper-bound-mm MM]
    [--upper-bound-tolerance-mm MM] [--purpose clearance|access] [--axis x|y|z]
    [--measure axis-start|axis-end|top|underside] [--rule ID] [--input NAME=VALUE] [--result NAME]
    [--read-from TEXT] [--point X,Y,Z] [--views-file PATH] [--view NAME_OR_ID] [--missing TEXT]
    [--source TEXT] [--reason TEXT] [--elements UUID,UUID,...] [--thread UUID] [--previous UUID]
    [--status open|approved|rejected|resolved] [--evidence TEXT] [--op-id UUID]
    [--revision-id UUID] [--actor-id UUID] [--project-id UUID] [--workspace-id UUID]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### record-list

read.

```text
record-list --store ROOT [--scope TEXT] [--elements UUID,UUID,...] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### edit-rib

write.

```text
edit-rib --store ROOT --target UUID [--length MM] [--depth MM] [--shape triangle|rectangle]
    [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID]
    [--workspace-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

## history

### inspect-history

read.

```text
inspect-history --store ROOT [--workspaces-root DIR] [--workspace-dir DIR] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### compact-history

write.

```text
compact-history --store ROOT (--keep-head | --keep N) [--dry-run] [--yes] [--backup DIR]
    [--no-backup] [--workspaces-root DIR] [--workspace-dir DIR] [--no-workspaces]
    [--ledger-tail N] [--orphan-grace-secs N] [--timeout-ms MS] [--cancel-after-ms MS]
```

## view

### snapshot-view

read.

```text
snapshot-view --plates N [--hide KIND,...] [--representation full|simplified]
    [--stand-in-simplified true|false] [--select UUID,...] [--revision SHA256] [--generation U64]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### inspect-view-changes

read.

```text
inspect-view-changes --plates N --edit move-first|resize-first|add-one|remove-last,...
    [--since TOKEN] [--stand-in-simplified true|false] [--revision SHA256] [--generation U64]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### clip-view

read.

```text
clip-view --plates N [--cut X,Y,Z,X,Y,Z;...] [--area MM,MM,MM,MM,MM,MM]
    [--stand-in-simplified true|false] [--revision SHA256] [--generation U64] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

## pick

### pick

read.

```text
pick --store ROOT --targets face,edge,vertex [--origin X,Y,Z] [--direction X,Y,Z] [--t-max MM]
    [--include-backfaces true|false] [--point X,Y,Z] [--radius MM] [--max-hits N]
    [--exclude KIND,...] [--timeout-ms MS] [--cancel-after-ms MS]
```

### snap

read.

```text
snap --store ROOT --point X,Y,Z [--radius MM] [--kinds KIND,...] [--max-hits N]
    [--plane OX,OY,OZ,XX,XY,XZ,YX,YY,YZ] [--origin X,Y,Z] [--direction X,Y,Z] [--aperture F]
    [--cursor-radius MM] [--reference-snaps true|false] [--geometry-snaps true|false]
    [--grid-snaps true|false] [--construction-snaps true|false] [--grids UUID,...]
    [--nearest true|false] [--from X,Y,Z] [--timeout-ms MS] [--cancel-after-ms MS]
```

### lookup-feature

read.

```text
lookup-feature --store ROOT --feature-id TEXT [--timeout-ms MS] [--cancel-after-ms MS]
```

### list-feature

read.

```text
list-feature --store ROOT --id UUID [--offset N] [--limit N] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### element-edges

read.

```text
element-edges --store ROOT --id UUID [--timeout-ms MS] [--cancel-after-ms MS]
```

## view_export

### export-view

write.

```text
export-view --out FILE (--store ROOT | --source FILE) [--with-definitions true|false]
    [--with-element UUID] [--with-grids true|false]
```

### screenshot-view

write.

```text
screenshot-view --out FILE (--store ROOT | --source FILE) [--width U32] [--height U32]
    [--samples 1|4] [--yaw RAD] [--pitch RAD] [--projection perspective|ortho] [--zoom EXP]
    [--pan MM,MM] [--colour-set TEXT] [--background light|dark] [--grids true|false]
```

## bom

### export-bom

write.

```text
export-bom --store ROOT --out FILE [--summary FILE] [--timeout-ms MS] [--cancel-after-ms MS]
```

## checks

### check-model

read.

```text
check-model --store ROOT [--revision UUID] [--element UUID] [--offset N] [--limit N]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### check-calculations

read.

```text
check-calculations --store ROOT [--revision UUID] [--element UUID] [--offset N] [--limit N]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

## schedules

### schedule-export

write.

```text
schedule-export --store ROOT --out FILE [--template FILE] [--schedule NAME] [--summary FILE]
    [--html FILE] [--timeout-ms MS] [--cancel-after-ms MS]
```

### schedule-define

write.

```text
schedule-define --store ROOT --name NAME --template FILE [--timeout-ms MS] [--cancel-after-ms MS]
```

### schedule-undefine

write.

```text
schedule-undefine --store ROOT --name NAME [--timeout-ms MS] [--cancel-after-ms MS]
```

### schedules

read.

```text
schedules --store ROOT [--timeout-ms MS] [--cancel-after-ms MS]
```

## drawing

### preview-drawing

write.

```text
preview-drawing --store ROOT --id UUID --drawing-id UUID --view-id UUID --dimension-id UUID
    --anchor-a FEATURE_ID --anchor-b FEATURE_ID [--name TEXT] [--plane front|top|right]
    [--scale N] [--origin X,Y] [--offset MM] [--decimals 0..3] [--intent-out FILE]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### create-drawing

write.

```text
create-drawing --store ROOT --document-dir DIR --op-id UUID --revision-id UUID --actor-id UUID
    --id UUID --drawing-id UUID --view-id UUID --dimension-id UUID --anchor-a FEATURE_ID
    --anchor-b FEATURE_ID [--name TEXT] [--view-title TEXT] [--subject UUID] [--views-file FILE]
    [--view SELECTOR] [--plane front|top|right] [--scale N] [--origin X,Y] [--offset MM]
    [--decimals 0..3] [--timeout-ms MS] [--cancel-after-ms MS]
```

### refresh-drawing

write.

```text
refresh-drawing --store ROOT --document-dir DIR --expected-head UUID --op-id UUID
    --revision-id UUID --actor-id UUID --id UUID --drawing-id UUID --view-id UUID
    --dimension-id UUID --anchor-a FEATURE_ID --anchor-b FEATURE_ID [--name TEXT]
    [--view-title TEXT] [--subject UUID] [--views-file FILE] [--view SELECTOR]
    [--plane front|top|right] [--scale N] [--origin X,Y] [--offset MM] [--decimals 0..3]
    [--timeout-ms MS] [--cancel-after-ms MS]
```

### edit-drafting

write.

```text
edit-drafting --document-dir DIR --expected-head UUID --op-id UUID --revision-id UUID
    --actor-id UUID [--layer UUID:name:on|off] [--drafting UUID:kind:X,Y,...] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### edit-views

write.

```text
edit-views --document-dir DIR --expected-head UUID --op-id UUID --revision-id UUID --actor-id UUID
    --placed-view SPEC [--placed-section SPEC] [--placed-detail SPEC] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### edit-sheet

write.

```text
edit-sheet --document-dir DIR --expected-head UUID --op-id UUID --revision-id UUID --actor-id UUID
    [--sheet-size SIZE] [--sheet-frame true|false] [--sheet-project TEXT] [--sheet-author TEXT]
    [--sheet-remove true] [--timeout-ms MS] [--cancel-after-ms MS]
```

### publish-drawing

write.

```text
publish-drawing --document-dir DIR --expected-head UUID --op-id UUID --revision-id UUID
    --actor-id UUID --version-id UUID [--timeout-ms MS] [--cancel-after-ms MS]
```

### inspect-drawing

read.

```text
inspect-drawing --document-dir DIR [--model-store ROOT] [--timeout-ms MS] [--cancel-after-ms MS]
```

### inspect-drawing-versions

read.

```text
inspect-drawing-versions --document-dir DIR [--timeout-ms MS] [--cancel-after-ms MS]
```

### export-drawing

write.

```text
export-drawing --document-dir DIR --version-id UUID --out FILE [--format svg|pdf]
    [--sheet a4|a3|a2|a1|a0] [--font liberation|arial] [--config-dir DIR] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### print-drawing

write.

```text
print-drawing --document-dir DIR --version-id UUID [--sheet a4|a3|a2|a1|a0] [--printer NAME]
    [--dry-run true|false] [--font liberation|arial] [--config-dir DIR] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

## start

### create-project

write.

```text
create-project [--parent DIR] [--name TEXT] [--unique-name true|false] [--here] [--config-dir DIR]
    [--environment ID] [--code CODE] [--sections LIST] [--op-id UUID] [--revision-id UUID]
    [--actor-id UUID] [--project-id UUID] [--workspace-id UUID] [--timeout-ms MS]
    [--cancel-after-ms MS]
```

### list-project

read.

```text
list-project --dir DIR [--timeout-ms MS] [--cancel-after-ms MS]
```

## commands

### commands

read.

```text
commands
```

## session

### session

read.

```text
session --store ROOT
```

### batch-open

read.

```text
batch-open
```

### batch-commit

write.

```text
batch-commit [--op-id UUID] [--revision-id UUID] [--timeout-ms MS] [--cancel-after-ms MS]
```

### batch-abort

read.

```text
batch-abort
```

### run-script

write.

```text
run-script --store ROOT --file FILE [--task-screenshot FILE] [--atomic-base SHA256]
```

## ids

### id-new

read.

```text
id-new [--count N]
```
