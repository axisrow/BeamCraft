#!/bin/sh
# Reproduces the long-arc mesh-budget refusal of axisrow/BeamCraft#629 (item 1) with plain
# CLI calls. Verified on fork master 34b3d4ad with the debug CLI; transcript.txt is the
# captured run.
#
# Usage: sh run.sh [PARENT_DIR]
#   PARENT_DIR  where the new store folder goes; default: ./repro, next to this script
# `beamcraft` must be on the PATH (cargo build -p beamcraft-cli builds target/debug/beamcraft).
set -e
P=${1:-"$(dirname "$0")/repro"}
mkdir -p "$P"
P=$(cd "$P" && pwd -P)      # --store takes an absolute physical path
S=$P/long-arc-repro

beamcraft create-project --parent "$P" --name long-arc-repro
echo                      # the CLI ends its reply without a newline
beamcraft define-profile --store "$S" --family i_shape --h 300 --b 150 --tw 7 --tf 10 --r 15
echo

# The reported command. It is refused and publishes nothing (exit code 2):
#   {"code":"LIMIT_EXCEEDED","message":"the swept mesh would exceed the 4096-vertex budget of
#   one member: a shorter arc, fewer path points or a section with fewer outline points fits"}
# The digest is the one define-profile prints above. It is content-derived, so it is the same
# on every machine; if yours prints another one, substitute it.
D=ab65a59b8176699770a235759253f6ea922ed4f49be99a14629927e30eff7516
beamcraft create-curved-beam --store "$S" --profile-digest "$D" --start 0,0,0 --end 10000,0,0 --radius 12000 --normal 0,0,1 || echo "create-curved-beam refused, exit code $?"

# Not part of the recorded case. The same arc as two halves of the same circle (the fabricator's
# split; the split point is the arc's own mid-arc point, 5000,1091.287885364285,0) fits today.
# Remove the leading "# " to build them, then open $S in the app to see the geometry.
# beamcraft create-curved-beam --store "$S" --profile-digest "$D" --start 0,0,0 --end 5000,1091.287885364285,0 --radius 12000 --normal 0,0,1
# beamcraft create-curved-beam --store "$S" --profile-digest "$D" --start 5000,1091.287885364285,0 --end 10000,0,0 --radius 12000 --normal 0,0,1
