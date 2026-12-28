#!/usr/bin/env bash
# Acceptance driver of issue 935 (fork axisrow/BeamCraft) for the change of PR 936: head
# da5bb640 against base bb7b27a3. Scratch harness on a scratch branch, never merged.
#
# usage: run.sh <tree: head|base> <bin-dir> <out-dir> <source-tree>
#
# Synthetic fixture. One 20K1 column (GOST 26020-83: h 195, b 200, tw 6.5, tf 10, r 13) of
# the russia environment, 15025 mm along +Z from the origin, section width along X and height
# along Y, so the flanges lie at y = +/-92.5. Twenty-five plates 152 x 100 x 10 sit on the top
# flange (y from 97.5 to 107.5), one per row i = 0..24 at z = 312.5 + 600 i. A row is a pair
# of M16 (17 mm hole) at x = -40 and +40 through that plate and the flange: 50 holes.
#
# Every write is one fresh CLI process with default options, so its wall time, peak RSS
# (VmHWM) and kernel counters belong to that write alone. Nothing here raises a limit.

set -u

TREE="${1:?tree: head or base}"
BIN="$(cd "${2:?bin dir}" && pwd)/beamcraft"
OUT="${3:?out dir}"
SRC="${4:?source tree}"
export BEAMCRAFT_ACCEPTANCE=1
export BEAMCRAFT_CONFIG_DIR="$OUT/config"
mkdir -p "$OUT/raw" "$OUT/config"
WORK="$(mktemp -d /tmp/bc935.XXXXXX)"
mkdir -p "$WORK/projects"
# JOB_T0 (seconds) is the job's start when the phases run as separate processes.
PHASE="${PHASE:-all}"
if [ -n "${JOB_T0:-}" ]; then START="$JOB_T0"; else START=$(date +%s); fi
BUDGET_S="${BUDGET_S:-4800}"
TSV="$OUT/writes.tsv"
SUMMARY="$OUT/summary.txt"
: > "$SUMMARY"
LAST_STATUS=0

PREFIX="019a7bf0-0000-7000-8000-000935"
ACTOR="${PREFIX}000001"
MEMBER="${PREFIX}010000"
uuid() { printf '%s%s%04x' "$PREFIX" "$1" "$2"; }
plate_id() { uuid 02 "$1"; }
group_id() { uuid 03 "$1"; }

# Notes go to the summary file and to stderr: stdout stays free for captured values.
note() {
  printf '%s\n' "$*" >> "$SUMMARY"
  printf '%s\n' "$*" >&2
}
kv() { printf '%s\n' "$1" | tr ' ' '\n' | awk -F= -v key="$2" '$1 == key { print $2 }'; }
z_of() { awk -v i="$1" 'BEGIN { printf "%.1f", 312.5 + 600 * i }'; }

# Runs one CLI process and records its wall time, exit, reply and counters.
LAST_OUT=""
run() {
  local scenario="$1" label="$2"
  shift 2
  local stem="$OUT/raw/$scenario.$label" t0 t1 status wall outcome code message counters peak
  t0=$(date +%s%N)
  "$BIN" "$@" > "$stem.out" 2> "$stem.err"
  status=$?
  t1=$(date +%s%N)
  LAST_OUT="$stem.out"
  wall=$(awk -v a="$t0" -v b="$t1" 'BEGIN { printf "%.3f", (b - a) / 1e9 }')
  outcome=$(jq -r '.outcome // "NOJSON"' "$stem.out" 2>/dev/null | head -n 1)
  code=$(jq -r '.code // ""' "$stem.out" 2>/dev/null | head -n 1)
  message=$(jq -r '(.message // "") | gsub("[\\t\\n]"; " ")' "$stem.out" 2>/dev/null | head -n 1)
  counters=$(grep -m 1 '^BC935 total ' "$stem.err" | cut -d ' ' -f 3-)
  peak=$(grep -m 1 '^BC935 peak_rss_kib ' "$stem.err" | cut -d ' ' -f 3)
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
    "$TREE" "$scenario" "$label" "$wall" "$status" "${outcome:-NOJSON}" "$code" \
    "$(kv "$counters" evals)" "$(kv "$counters" analyses)" "$(kv "$counters" cert_exact)" \
    "$(kv "$counters" cert_max)" "$(kv "$counters" ops_exact)" "${peak:-}" "$message" >> "$TSV"
  note "WRITE $TREE $scenario $label wall=${wall}s exit=$status outcome=${outcome:-NOJSON} code=${code:-none} ${counters:-no-counters} peak_kib=${peak:-none}"
  if [ -n "$message" ]; then note "  message: $message"; fi
  LAST_STATUS="$status"
  return 0
}

# Starts a scenario on a fresh project of the russia environment.
new_store() {
  SC="$1"
  run "$SC" project create-project --parent "$WORK/projects" --name "$SC" \
    --actor-id "$ACTOR" --config-dir "$OUT/config" --environment russia
  STORE=$(jq -r '.project.path // ""' "$LAST_OUT" 2>/dev/null)
  if [ -z "$STORE" ]; then note "SETUP FAILED $TREE $SC: create-project gave no store path"; fi
}

add_member() {
  run "$SC" member create-member --store "$STORE" --kind column --start 0,0,0 --end 0,0,15025 \
    --profile 20K1 --material Steel --name C --new-id "$MEMBER"
  note "MEMBER $TREE $SC digest=$(jq -r '.member.mesh_digest // "none"' "$LAST_OUT" 2>/dev/null)"
}

# Adds `count` plates of the given width from row `first`, each in its own revision of one process.
add_plates() {
  local count="$1" width="${2:-152}" first="${3:-0}" i z half line
  local file="$OUT/raw/$SC.plates.$first.$((first + count - 1)).json"
  half=$(awk -v w="$width" 'BEGIN { printf "%.1f", -w / 2 }')
  echo '[' > "$file"
  for ((i = first; i < first + count; i++)); do
    z=$(awk -v i="$i" 'BEGIN { printf "%.1f", 262.5 + 600 * i }')
    line=$(printf \
      '["create-plate","--store","%s","--name","P%d","--new-id","%s","--width","%s","--length","100","--thickness","10","--thickness-side","middle","--material","Steel","--plane","%s,102.5,%s,1,0,0,0,0,1"]' \
      "$STORE" "$i" "$(plate_id "$i")" "$width" "$half" "$z")
    if [ "$i" -eq "$first" ]; then echo "$line" >> "$file"; else echo ",$line" >> "$file"; fi
  done
  echo ']' >> "$file"
  run "$SC" "plates$count.$first" run-script --store "$STORE" --file "$file"
  note "PLATES $TREE $SC count=$count width=$width rows=$first..$((first + count - 1))"
}

# One row: a pair of M16 at x = -half and +half through the plate and the top flange.
pair() {
  local row="$1" half="$2" id="$3" tag="$4" z gap
  z=$(z_of "$row")
  gap=$(awk -v h="$half" 'BEGIN { printf "%.1f", 2 * h }')
  run "$SC" "pair$row$tag" create-bolt-group --store "$STORE" --name "G$row" --new-id "$id" \
    --parts "$MEMBER,$(plate_id "$row")" --designation M16 \
    --point1 "-$half,107.5,$z" --point2 "$half,107.5,$z" --plane-normal 0,-1,0 \
    --offset-start 0 --spacings "$gap"
}

# `count` rows from row `first` in one group: rows centred on x = 0, 80 apart.
rows() {
  local count="$1" first="${2:-0}" i parts="$MEMBER" z1 z2
  for ((i = first; i < first + count; i++)); do parts="$parts,$(plate_id "$i")"; done
  z1=$(z_of "$first")
  z2=$(z_of $((first + count - 1)))
  run "$SC" "rows$count.$first" create-bolt-group --store "$STORE" --name "R$first" \
    --new-id "$(group_id "$first")" --parts "$parts" --designation M16 \
    --point1 "0,107.5,$z1" --point2 "0,107.5,$z2" --plane-normal 0,-1,0 --offset-start 0 \
    --count "$count" --pitch 600 --row-spacings 80
}

# Rows `first`..`last` as one bolt_group entry each, in one import document.
import_pairs() {
  local first="$1" last="$2" ids="[" plates="[" i fastener
  local file="$OUT/raw/$SC.import.$first.$last.json"
  run "$SC" fastener define-fastener --store "$STORE" \
    --fastener-library "$SRC/environments/russia/gost-fasteners.usda" --designation M16
  fastener=$(jq -r '.definition.digest // ""' "$LAST_OUT" 2>/dev/null)
  for ((i = first; i <= last; i++)); do
    if [ "$i" -gt "$first" ]; then ids="$ids,"; plates="$plates,"; fi
    ids="$ids\"$(group_id "$i")\""
    plates="$plates\"$(plate_id "$i")\""
  done
  ids="$ids]"
  plates="$plates]"
  jq -n --arg m "$MEMBER" --arg f "$fastener" --argjson ids "$ids" --argjson plates "$plates" \
    --argjson a "$first" --argjson b "$last" '
    {elements: [range($a; $b + 1) as $i |
      {kind: "bolt_group", id: $ids[$i], name: ("I" + ($i | tostring)),
       parts: [$m, $plates[$i]], fastener: $f,
       point1_mm: [-40, 107.5, (312.5 + 600 * $i)], point2_mm: [40, 107.5, (312.5 + 600 * $i)],
       plane_normal_mm: [0, -1, 0], offset_start_mm: 0,
       spacing: {spacings: {spacings_mm: [80]}}}]}' > "$file"
  run "$SC" "import.$first.$last" import-elements --file "$file" --store "$STORE"
  note "IMPORT $TREE $SC rows=$first..$last counts=$(jq -c '.counts // "none"' "$LAST_OUT" 2>/dev/null)"
}

head_id() {
  run "$SC" "head.$1" open-revision --store "$STORE"
  jq -r '.revision_id // "none"' "$LAST_OUT" 2>/dev/null
}

# A refused write must publish nothing: the head revision stays the one recorded before it.
same_head() {
  local expected="$1" label="$2" now
  now=$(head_id "after.$label")
  if [ -n "$expected" ] && [ "$now" = "$expected" ]; then
    note "HEAD $TREE $SC after $label: unchanged ($now)"
  else
    note "HEAD $TREE $SC after $label: CHANGED (before=$expected after=$now)"
  fi
}

inspect() {
  local out members plates_holes
  run "$SC" "inspect.$1" inspect-elements --store "$STORE"
  out="$LAST_OUT"
  members=$(jq -r '.members[0] // {} |
    "digest=\(.mesh_digest // "none") holes=\(.hole_records // [] | length) triangles=\(.triangles // "none") removed_mm3=\(.quantities.removed_volume_mm3 // "none")"' \
    "$out" 2>/dev/null | tr '\n' ' ')
  plates_holes=$(jq -r '[.plates[]? | (.hole_records // []) | length] | add // 0' "$out" 2>/dev/null)
  note "INSPECT $TREE $SC $1 member: $members plates=$(jq -r '.plate_count // "none"' "$out" 2>/dev/null) plate_holes=$plates_holes groups=$(jq -r '(.bolt_groups // []) | length' "$out" 2>/dev/null)"
  note "BOUNDS $TREE $SC $(jq -c '[.snapshot.elements[]? | {kind, min: .world_min_mm, max: .world_max_mm}][0:2]' "$out" 2>/dev/null)"
}

check_model() {
  run "$SC" "check.$1" check-model --store "$STORE"
  note "CHECK $TREE $SC status=$(jq -r '.status // "none"' "$LAST_OUT" 2>/dev/null) findings=$(jq -r '(.findings // []) | length' "$LAST_OUT" 2>/dev/null)"
}

# Reaches `n` holes (n even) in one batch write on a fresh project.
point() {
  local n="$1"
  new_store "p$n"
  add_member
  if [ "$n" -gt 0 ]; then
    add_plates $((n / 2))
    rows $((n / 2))
  fi
  inspect final
  check_model final
}

# The 16-hole plate of the kernel budget test: `segments` edges per 20 mm hole. It stands
# clear of the column (the first run placed it inside, which turned the clash check unknown).
capacity_plate() {
  local segments="$1" holes="" row col
  for row in 0 1 2 3; do
    for col in 0 1 2 3; do
      if [ -n "$holes" ]; then holes="$holes;"; fi
      holes="$holes$((25 + 50 * col)),$((25 + 50 * row)),20"
    done
  done
  run refusals "capacity$segments" create-plate --store "$STORE" --name "CAP$segments" \
    --new-id "$(uuid 04 "$segments")" --width 200 --length 200 --thickness 5 --material Steel \
    --translation 1000,1000,0 --hole-round "$holes" --hole-segments "$segments"
}

# A bolt through the flange of a rolled column: the member frame is no longer the frame the
# member-hole operation serves, so the hole must refuse whichever tree is measured.
rolled() {
  local before
  new_store rolled
  run rolled member create-member --store "$STORE" --kind column --start 0,0,0 --end 0,0,15025 \
    --profile 20K1 --material Steel --name C --new-id "$MEMBER" --roll 1.5707963267948966
  before=$(head_id before)
  # A quarter turn about +Z moves the top flange to x = -92.5; the pair runs along Y.
  run rolled "pair" create-bolt-group --store "$STORE" --name GR --new-id "$(uuid 05 1)" \
    --parts "$MEMBER" --designation M16 --point1 -97.5,-40,312.5 --point2 -97.5,40,312.5 \
    --plane-normal 1,0,0 --offset-start 0 --spacings 80
  same_head "$before" rolled
  inspect final
}

# A document of three pair entries whose middle one repeats row 5 under another id: the two
# valid entries land and the refused one leaves no record.
mixed() {
  local file fastener
  entry() {
    printf '{"kind":"bolt_group","id":"%s","name":"M%s","parts":["%s","%s"],"fastener":"%s","point1_mm":[-40,107.5,%s],"point2_mm":[40,107.5,%s],"plane_normal_mm":[0,-1,0],"offset_start_mm":0,"spacing":{"spacings":{"spacings_mm":[80]}}}' \
      "$1" "$2" "$MEMBER" "$(plate_id "$2")" "$fastener" "$(z_of "$2")" "$(z_of "$2")"
  }
  new_store mixed
  add_member
  add_plates 7
  run "$SC" fastener define-fastener --store "$STORE" \
    --fastener-library "$SRC/environments/russia/gost-fasteners.usda" --designation M16
  fastener=$(jq -r '.definition.digest // ""' "$LAST_OUT" 2>/dev/null)
  file="$OUT/raw/$SC.import.mixed.json"
  printf '{"elements":[%s,%s,%s]}' "$(entry "$(group_id 5)" 5)" "$(entry "$(group_id 80)" 5)" \
    "$(entry "$(group_id 6)" 6)" > "$file"
  run "$SC" import.mixed import-elements --file "$file" --store "$STORE"
  note "IMPORT $TREE $SC mixed counts=$(jq -c '.counts // "none"' "$LAST_OUT" 2>/dev/null) entries=$(jq -c '[.entries[]? | {index, authored, code}]' "$LAST_OUT" 2>/dev/null)"
  inspect final
  note "MIXED $TREE $SC holes per plate=$(jq -c '[.plates[]? | {name, holes: ((.hole_records // []) | length), owners: ([.hole_records[]?.generated_by] | unique | length)}]' "$LAST_OUT" 2>/dev/null)"
  check_model final
}

# Intersecting, out-of-range and unsupported geometry, and capacity exhaustion, must refuse
# without publishing a revision.
refusals() {
  local before
  new_store refusals
  add_member
  add_plates 3 200
  pair 0 40 "$(group_id 0)" ""
  inspect pair0
  before=$(head_id before)
  pair 0 40 "$(group_id 90)" overlap
  same_head "$before" overlap
  pair 1 93 "$(group_id 91)" edge
  same_head "$before" edge
  pair 2 8 "$(group_id 92)" web
  same_head "$before" web
  pair 2 14 "$(group_id 93)" fillet
  same_head "$before" fillet
  capacity_plate 120
  capacity_plate 128
  capacity_plate 144
  capacity_plate 160
  capacity_plate 176
  inspect final
  check_model final
  rolled
}

# Twenty-five pair writes or `count` of them, each its own process and revision. The series
# stops at the first write that does not land, as a user's would.
writes() {
  local count="$1" i
  new_store "writes$count"
  add_member
  add_plates "$count"
  for ((i = 0; i < count; i++)); do
    pair "$i" 40 "$(group_id "$i")" ""
    if [ "$LAST_STATUS" -ne 0 ]; then note "SERIES $TREE writes$count stopped at write $((i + 1)) (row $i)"; break; fi
  done
  inspect final
  check_model final
}

optional() {
  local estimate="$1" what="$2" elapsed
  elapsed=$(( $(date +%s) - START ))
  if [ $((elapsed + estimate)) -gt "$BUDGET_S" ]; then
    note "SKIP $TREE $what: $((BUDGET_S - elapsed)) s of the budget remain, about $estimate s needed"
    return 1
  fi
  return 0
}

note "START tree=$TREE phase=$PHASE bin=$BIN budget_s=$BUDGET_S"

# The smoke phase holds the cheap writes, so a wrong recipe shows in its own artifact.
smoke_head() {
  point 0
  point 12
  refusals
}
rest_head() {
  local n
  for n in 24 36 38 50; do point "$n"; done
  new_store import12;  add_member; add_plates 12; import_pairs 0 11; inspect final; check_model final
  new_store import25;  add_member; add_plates 25; import_pairs 0 24; inspect final; check_model final
  new_store group18pair; add_member; add_plates 25
  rows 18
  pair 18 40 "$(group_id 18)" ""
  inspect final
  check_model final
  writes 25
  mixed
}
smoke_base() {
  refusals
  point 12
}
# A copy of an earlier store of this run, as a user's copy of a project.
clone_of() {
  cp -a "$WORK/projects/$1" "$WORK/projects/$2"
  SC="$2"
  STORE="$WORK/projects/$2"
}

# The 38th and 39th holes after a base-authored 36-hole store: the sentence of the issue.
after_36() {
  local before
  before=$(head_id base36)
  clone_of p36 p38clone
  add_plates 7 152 18
  pair 18 40 "$(group_id 18)" ""
  same_head "$before" pair19
  inspect final
  clone_of p36 p50clone
  add_plates 7 152 18
  rows 7 18
  same_head "$before" rows19to25
  inspect final
}

rest_base() {
  # Most valuable first: the budget bounds the tail. BASE_LONG selects the set:
  # 0 the short writes only, 1 the first set, 2 the pair after 36 holes and the full series.
  local before
  if [ "${BASE_LONG:-1}" = 0 ]; then
    point 24
    mixed
    return 0
  fi
  if [ "${BASE_LONG:-1}" = 2 ]; then
    point 36
    after_36
    point 38
    writes 25
    return 0
  fi
  point 36
  after_36
  point 24
  if optional 1200 "writes12"; then writes 12; fi
  if optional 2400 "p50 (one 25-row batch)"; then point 50; fi
}

case "$TREE/$PHASE" in
  head/all)   smoke_head; rest_head ;;
  head/smoke) smoke_head ;;
  head/rest)  rest_head ;;
  base/all)   smoke_base; rest_base ;;
  base/smoke) smoke_base ;;
  base/rest)  rest_base ;;
  *) note "unknown tree/phase $TREE/$PHASE" ;;
esac

# Every member evaluation of every process, one table.
{
  printf 'process\teval\tholes\tok\tcode\tfield\tns\tanalyses\tcert_exact\tcert_max\tops_exact\ttriangles\n'
  awk '
    FNR == 1 { stem = FILENAME; sub(/^.*\//, "", stem); sub(/\.err$/, "", stem) }
    /^BC935 eval=/ {
      line = stem
      for (i = 2; i <= NF; i++) { split($i, pair, "="); line = line "\t" pair[2] }
      print line
    }' "$OUT"/raw/*.err
} > "$OUT/evals.tsv"

note "END tree=$TREE elapsed_s=$(( $(date +%s) - START ))"
