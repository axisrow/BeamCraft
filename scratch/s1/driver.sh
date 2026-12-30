#!/usr/bin/env bash
# scratch: S1 delta benchmark for issue 851 slice S1 (PR 950); never merge.
# Runs the same command matrix on this branch's binary: a store of 1,000 or
# 5,000 elements (the 2026-12-26 plain-members recipe), a fresh copy per run,
# warm-up plus three timed runs per command, medians and reply digests logged
# for the byte-equality check against the other variant's run. Every identity
# is fixed, so the store, the replies and the head-manifest inventories must be
# byte-identical across the two variants; only the wall times may differ.
set -euo pipefail

profile="${1:?usage: driver.sh PROFILE ELEMENTS}"
elements="${2:?usage: driver.sh PROFILE ELEMENTS}"
# S1_BIN overrides the binary under test and S1_VARIANT tags the outputs, so
# two variants can be measured back to back on one host (the A/B workflow).
bin="${S1_BIN:-target/$profile/beamcraft}"
variant="${S1_VARIANT:+-$S1_VARIANT}"
T="$RUNNER_TEMP"
OUT="$T/replies-$profile-$elements$variant"
WALLS="$T/walls-$profile-$elements$variant.txt"
LOG="$T/bench-$profile-$elements$variant.log"
mkdir -p "$OUT"
: > "$WALLS"
: > "$LOG"
export BEAMCRAFT_CONFIG_DIR="$T/bc-config"
export BEAMCRAFT_CHECKS_SUMMARY=off
mkdir -p "$BEAMCRAFT_CONFIG_DIR"

uuid() { printf '01900000-0000-7000-8000-%012d' "$1"; }
log() { echo "$@" | tee -a "$LOG"; }

# cli OUT args...: stdout to OUT, stderr to the log. A refusal is loud: the
# command and the reply's first bytes land in the step log before the driver
# stops, so a changed CLI contract names itself.
cli() {
  local out="$1"; shift
  if ! "$bin" "$@" --timeout-ms 120000 > "$out" 2>>"$LOG"; then
    log "CLI_REFUSED cmd=$* reply=$(head -c 600 "$out" 2>/dev/null | tr '\n' ' ')"
    return 1
  fi
}

# headhash STORE: sha256 of the sorted blob inventory, the head manifest included.
headhash() { find "$1/blobs" -type f -printf '%P\n' 2>/dev/null | sort | sha256sum | cut -d' ' -f1; }

# canon REPLY: the sha256 of the serialized reply after the run-local identities
# are stripped at any depth: the time-based uuid7 project/workspace ids, the
# manifest and base-revision digests derived from them, the per-layer digests
# of a seed whose layer bytes embed the project identity (a "digest" key beside
# a "role" key), the revision ids and the view tokens. The base and S1 variants
# must agree on this hash for every reply; every content digest (mesh, material,
# profile, structure) keeps its coverage.
canon() {
  jq -cS 'walk(
    if type == "object" then
      (if has("digest") and has("role") then del(.digest) else . end)
      | with_entries(select(.key != "base" and .key != "project_id" and .key != "workspace_id"
        and .key != "manifest_digest" and .key != "revision_id" and .key != "pin_revision"
        and .key != "project_id_record" and .key != "token"))
    else . end
  )' "$1" 2>/dev/null | sha256sum | cut -d" " -f1
}

# timed LABEL SRC args...: warm-up plus three runs on fresh copies of SRC; each
# timed run logs its wall ms, the manifest inventory hash and the outcome.
timed() {
  local label="$1" src="$2"; shift 2
  local run rs t0 t1 hash median
  for run in warmup 1 2 3; do
    rs="$T/copy"
    rm -rf "$rs"
    cp -a "$src" "$rs"
    t0=$(date +%s%N)
    "$bin" "$@" --store "$rs" --timeout-ms 120000 \
      > "$OUT/$label-$run.json" 2> "$OUT/$label-$run.err" || true
    t1=$(date +%s%N)
    echo "$label $run $(( (t1 - t0) / 1000000 ))" >> "$WALLS"
    hash=$(headhash "$rs")
    echo "$label $run manifest=$hash" >> "$LOG"
    grep -m1 -o '"outcome"[^,}]*' "$OUT/$label-$run.json" >> "$LOG" || true
    grep -m1 -o '"code"[^,}]*' "$OUT/$label-$run.json" >> "$LOG" || true
    echo "$label $run canon=$(canon "$OUT/$label-$run.json")" >> "$LOG"
  done
  median=$(grep "^$label " "$WALLS" | grep -v warmup | awk '{ print $3 }' | sort -g | sed -n 2p)
  log "MEDIAN label=$label profile=$profile elements=$elements ms=$median"
}

# timed_session LABEL SRC STDIN: the session flow, same measurement.
timed_session() {
  local label="$1" src="$2" stdin_file="$3"
  local run rs t0 t1 hash median
  for run in warmup 1 2 3; do
    rs="$T/copy"
    rm -rf "$rs"
    cp -a "$src" "$rs"
    t0=$(date +%s%N)
    "$bin" session --store "$rs" < "$stdin_file" \
      > "$OUT/$label-$run.json" 2> "$OUT/$label-$run.err" || true
    t1=$(date +%s%N)
    echo "$label $run $(( (t1 - t0) / 1000000 ))" >> "$WALLS"
    hash=$(headhash "$rs")
    echo "$label $run manifest=$hash" >> "$LOG"
    grep -m1 -c '"outcome"' "$OUT/$label-$run.json" >> "$LOG" || true
    echo "$label $run canon=$(canon "$OUT/$label-$run.json")" >> "$LOG"
  done
  median=$(grep "^$label " "$WALLS" | grep -v warmup | awk '{ print $3 }' | sort -g | sed -n 2p)
  log "MEDIAN label=$label profile=$profile elements=$elements ms=$median"
}

# --- the stores: blank project, one i_shape profile, one material, 5 sources, arrays ---
DIRS=("0,1,0" "0,0.984808,0.173648" "0,0.939693,0.342020" "0,0.866025,0.500000" \
      "0,0.766044,0.642788" "0,0.642788,0.766044" "0,0.500000,0.866025" \
      "0,0.342020,0.939693" "0,0.173648,0.984808" "0,0,1" "0,-0.173648,0.984808")

build_store() {
  local dest="$1" total="$2" j=0 count
  rm -rf "$dest"
  cli "$T/proj.json" create-project --parent "$T" --name "$(basename "$dest")" \
    --op-id "$(uuid 101)" --revision-id "$(uuid 102)" --actor-id "$(uuid 100)"
  cli "$T/mat.json" define-material --store "$dest" --density 7850 \
    --op-id "$(uuid 103)" --revision-id "$(uuid 104)" --actor-id "$(uuid 100)"
  cli "$T/prof.json" define-profile --store "$dest" --family i_shape \
    --h 200 --b 100 --tw 5.6 --tf 8.5 --r 12 --designation IPE200 \
    --op-id "$(uuid 105)" --revision-id "$(uuid 106)" --actor-id "$(uuid 100)"
  "$bin" definitions --store "$dest" --timeout-ms 120000 > "$T/defs.json" 2>>"$LOG"
  pd=$(jq -r '[.. | objects | select(.designation? == "IPE200") | .digest? // empty] | first // empty' "$T/defs.json")
  md=$(jq -r '[.. | objects | select((.kind? // "") | ascii_downcase | contains("material")) | .digest? // empty] | first // empty' "$T/defs.json")
  if [ -z "$pd" ] || [ -z "$md" ]; then
    log "DRIVER_FAILED digest extraction"
    exit 1
  fi
  if [ ! -f "$T/digests.txt" ]; then
    printf 'pd=%s\nmd=%s\n' "$pd" "$md" > "$T/digests.txt"
  fi
  local sources i x
  sources="$(uuid 11),$(uuid 12),$(uuid 13),$(uuid 14),$(uuid 15)"
  if [ "$total" -gt 0 ]; then
    for i in 0 1 2 3 4; do
      x=$((i * 10000))
      cli "$T/m$i.json" create-member --store "$dest" \
        --start "$x,0,0" --end "$((x + 3000)),0,0" \
        --profile-digest "$pd" --material-digest "$md" \
        --new-id "$(uuid $((11 + i)))" \
        --op-id "$(uuid $((110 + i)))" --revision-id "$(uuid $((120 + i)))" --actor-id "$(uuid 100)"
    done
  fi
  local counts=()
  if [ "$total" -gt 0 ]; then
    local rest=$((total - 5))
    counts+=(19)
    rest=$((rest - 5 * 19))
    counts+=(80)
    rest=$((rest - 5 * 80))
    while [ "$rest" -gt 0 ]; do
      counts+=(100)
      rest=$((rest - 500))
    done
  fi
  for count in "${counts[@]}"; do
    cli "$T/a$j.json" array-linear --store "$dest" --id "$sources" \
      --distances "$count*6000" --direction "${DIRS[$j]}" \
      --op-id "$(uuid $((200 + j)))" --revision-id "$(uuid $((300 + j)))" --actor-id "$(uuid 100)"
    j=$((j + 1))
  done
  log "STORE built profile=$profile elements=$elements dir=$dest pd=$pd"
}

# The definitions-only seed for the first create-member.
build_store "$T/seed" 0
pd=$(sed -n 1p "$T/digests.txt" | cut -d= -f2)
md=$(sed -n 2p "$T/digests.txt" | cut -d= -f2)
log "digests pd=$pd md=$md"

# --- the element store of this job ---
store="$T/plain-$elements"
if [ "$elements" = 5000 ]; then
  build_store "$store" 5000
else
  build_store "$store" 1000
fi

# --- first create-member: on a fresh copy of the definitions-only seed ---
timed first-member "$T/seed" create-member \
  --start 0,-20000,1000 --end 3000,-20000,1000 \
  --profile-digest "$pd" --material-digest "$md" \
  --new-id "$(uuid 401)" --op-id "$(uuid 402)" --revision-id "$(uuid 403)" --actor-id "$(uuid 100)"

# --- last create-member on the element store ---
timed last-member "$store" create-member \
  --start 0,-20000,1000 --end 3000,-20000,1000 \
  --profile-digest "$pd" --material-digest "$md" \
  --new-id "$(uuid 401)" --op-id "$(uuid 402)" --revision-id "$(uuid 403)" --actor-id "$(uuid 100)"

# --- peak RSS of one last create-member ---
rs="$T/copy"
rm -rf "$rs"
cp -a "$store" "$rs"
/usr/bin/time -v "$bin" create-member --store "$rs" --timeout-ms 120000 \
  --start 0,-20000,1000 --end 3000,-20000,1000 \
  --profile-digest "$pd" --material-digest "$md" \
  --new-id "$(uuid 401)" --op-id "$(uuid 402)" --revision-id "$(uuid 403)" --actor-id "$(uuid 100)" \
  > "$OUT/rss.json" 2> "$T/time.txt" || true
grep "Maximum resident" "$T/time.txt" >> "$LOG" || log "RSS line missing"

# --- batch rows: one and three drafted create-members plus batch-commit ---
# A session line carries the session's own --store, and batch-commit takes only
# identity and control options, so no timeout option on it.
make_batch() {
  local file="$1" rows="$2" k y
  printf 'batch-open\n' > "$file"
  for ((k = 0; k < rows; k++)); do
    y=$((20000 + k * 10000))
    printf 'create-member --store %s --start 0,-%s,1000 --end 3000,-%s,1000 --profile-digest %s --material-digest %s --new-id %s --op-id %s --actor-id %s --timeout-ms 120000\n' \
      "$T/copy" "$y" "$y" "$pd" "$md" "$(uuid $((600 + k)))" "$(uuid $((700 + k)))" "$(uuid 100)" >> "$file"
  done
  printf 'batch-commit --op-id %s --revision-id %s --actor-id %s\n' \
    "$(uuid 800)" "$(uuid 801)" "$(uuid 100)" >> "$file"
}
make_batch "$T/batch1.txt" 1
make_batch "$T/batch3.txt" 3
timed_session batch1 "$store" "$T/batch1.txt"
timed_session batch3 "$store" "$T/batch3.txt"

# --- array-linear, 100 copies of each of the five sources, on the element store ---
timed array100 "$store" array-linear --id "$(uuid 11),$(uuid 12),$(uuid 13),$(uuid 14),$(uuid 15)" \
  --distances "100*6000" --direction "0,-1,0" \
  --op-id "$(uuid 810)" --revision-id "$(uuid 811)" --actor-id "$(uuid 100)"

# --- the read commands ---
timed open-rev "$store" open-revision
timed inspect-page "$store" inspect-elements --offset 0 --limit 20
timed check-model "$store" check-model

# --- reply digests: must match the other variant byte for byte ---
( cd "$OUT" && sha256sum -- *.json | sort -k2 ) >> "$LOG" 2>/dev/null || true
log "DRIVER_DONE profile=$profile elements=$elements"
