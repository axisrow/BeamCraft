# Long-arc mesh-budget repro: axisrow/BeamCraft#629, item 1

An inspectable store for the command whose refusal is parked with the upstream maintainer in
Apibim-com/BeamCraft#769 ("the mesh limit for long curved members remains open until the owner
can inspect a reproducible model of the reported beam"):

```
beamcraft create-curved-beam --store S --profile-digest D --start 0,0,0 --end 10000,0,0 --radius 12000 --normal 0,0,1
```

`D` is the digest that `beamcraft define-profile --store S --family i_shape --h 300 --b 150
--tw 7 --tf 10 --r 15` prints. The command is refused with exit code 2 and `LIMIT_EXCEEDED`:
"the swept mesh would exceed the 4096-vertex budget of one member: a shorter arc, fewer path
points or a section with fewer outline points fits".

Built on 2026-12-10 with the debug `beamcraft` CLI of fork master `34b3d4ad`. This branch is an
orphan commit that holds only this package. Nothing in it is product source.

## Contents

| Path | What it is |
|---|---|
| `store/long-arc-repro/` | The store as the run left it: the project and the section definition (digest `ab65a59b8176699770a235759253f6ea922ed4f49be99a14629927e30eff7516`), no members. The refused command publishes nothing. |
| `run.sh` | The same calls as plain CLI commands: create the store, define the section, run the refusing command. Its last two lines, commented out, build the arc as two 5 m halves, which fit today. |
| `transcript.txt` | `sh -x run.sh` captured: every command with its output and exit codes. |

## Use it

Open the committed store in the app:

```
beamcraft-ui --store store/long-arc-repro
```

Or rebuild the same state from scratch and read the refusal in a terminal (`beamcraft` on the
`PATH`):

```
sh run.sh              # new store in ./repro/long-arc-repro
sh run.sh some/dir     # new store in some/dir/long-arc-repro
```

A build whose model schema pin differs from `34b3d4ad` may refuse the committed store as
unsupported; `run.sh` then rebuilds the same state in seconds.
