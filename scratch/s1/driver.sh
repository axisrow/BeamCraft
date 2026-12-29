#!/usr/bin/env bash
# scratch: Step 0 phase timing for issue 851 slice S1 (go/no-go); never merge.
# Builds the plain-members store of the 2026-12-26 recipe stopped at exactly 5,000
# elements (five IPE200 sources, then 5x19, 5x80 and nine 5x100 linear arrays along
# fan directions psi = 10 deg * k, spacing 6000, no two members touching), then
# times one create-member composition in its own process with the patched binary:
# a warm-up plus three timed runs on fresh copies of the same store, checks off.
set -euo pipefail

profile="${1:?usage: driver.sh PROFILE}"
bin="target/$profile/beamcraft"
S="$RUNNER_TEMP/s1store"
LOG="$RUNNER_TEMP/s1-phases-$profile.log"
WALLS="$RUNNER_TEMP/s1-walls-$profile.txt"
: > "$LOG"
: > "$WALLS"
export BEAMCRAFT_CONFIG_DIR="$RUNNER_TEMP/bc-config"
export BEAMCRAFT_CHECKS_SUMMARY=off
mkdir -p "$BEAMCRAFT_CONFIG_DIR"

uuid() { printf '01900000-0000-7000-8000-%012d' "$1"; }
cli() {
  # cli OUTFILE args... : stdout to OUTFILE, stderr appended to the timing log
  local out="$1"
  shift
  "$bin" "$@" --timeout-ms 120000 > "$out" 2>>"$LOG"
}

# --- the store: blank project, one i_shape profile, one material, 5 sources, 11 arrays ---
rm -rf "$S"
cli "$RUNNER_TEMP/proj.json" create-project --parent "$RUNNER_TEMP" --name s1store \
  --op-id "$(uuid 101)" --revision-id "$(uuid 102)" --actor-id "$(uuid 100)"
cli "$RUNNER_TEMP/mat.json" define-material --store "$S" --density 7850 \
  --op-id "$(uuid 103)" --revision-id "$(uuid 104)" --actor-id "$(uuid 100)"
cli "$RUNNER_TEMP/prof.json" define-profile --store "$S" --family i_shape \
  --h 200 --b 100 --tw 5.6 --tf 8.5 --r 12 --designation IPE200 \
  --op-id "$(uuid 105)" --revision-id "$(uuid 106)" --actor-id "$(uuid 100)"

"$bin" definitions --store "$S" --timeout-ms 120000 > "$RUNNER_TEMP/defs.json" 2>>"$LOG"
pd=$(jq -r '[.. | objects | select((.kind? // "") | ascii_downcase | contains("profile")) | .digest? // empty] | first // empty' "$RUNNER_TEMP/defs.json")
md=$(jq -r '[.. | objects | select((.kind? // "") | ascii_downcase | contains("material")) | .digest? // empty] | first // empty' "$RUNNER_TEMP/defs.json")
{
  echo "profile_digest=$pd"
  echo "material_digest=$md"
  head -c 600 "$RUNNER_TEMP/defs.json"
  echo
} >> "$LOG"
if [ -z "$pd" ] || [ -z "$md" ]; then
  echo "S1_DRIVER_FAILED digest extraction" >> "$LOG"
  exit 1
fi

sources="$(uuid 11),$(uuid 12),$(uuid 13),$(uuid 14),$(uuid 15)"
for i in 0 1 2 3 4; do
  x=$((i * 10000))
  cli "$RUNNER_TEMP/m$i.json" create-member --store "$S" \
    --start "$x,0,0" --end "$((x + 3000)),0,0" \
    --profile-digest "$pd" --material-digest "$md" \
    --new-id "$(uuid $((11 + i)))" \
    --op-id "$(uuid $((110 + i)))" --revision-id "$(uuid $((120 + i)))" --actor-id "$(uuid 100)"
done

counts=(19 80 100 100 100 100 100 100 100 100 100)
dirs=("0,1,0" "0,0.984808,0.173648" "0,0.939693,0.342020" "0,0.866025,0.500000" \
      "0,0.766044,0.642788" "0,0.642788,0.766044" "0,0.500000,0.866025" \
      "0,0.342020,0.939693" "0,0.173648,0.984808" "0,0,1" "0,-0.173648,0.984808")
for j in 0 1 2 3 4 5 6 7 8 9 10; do
  cli "$RUNNER_TEMP/a$j.json" array-linear --store "$S" --id "$sources" \
    --count "${counts[$j]}" --direction "${dirs[$j]}" --spacing 6000
done

# --- the timed composition: warm-up plus three runs on fresh copies of the store ---
new_id="$(uuid 20)"
for run in warmup 1 2 3; do
  rs="$RUNNER_TEMP/store-$run"
  rm -rf "$rs"
  cp -a "$S" "$rs"
  t0=$(date +%s%N)
  if [ "$run" = warmup ]; then
    "$bin" create-member --store "$rs" --timeout-ms 120000 \
      --start 0,-20000,1000 --end 3000,-20000,1000 \
      --profile-digest "$pd" --material-digest "$md" --new-id "$new_id" \
      --op-id "$(uuid 401)" --revision-id "$(uuid 402)" --actor-id "$(uuid 100)" \
      > "$RUNNER_TEMP/reply-warmup.json" 2>"$RUNNER_TEMP/warmup.err"
  else
    BEAMCRAFT_S1_PHASE_TIMING=on "$bin" create-member --store "$rs" --timeout-ms 120000 \
      --start 0,-20000,1000 --end 3000,-20000,1000 \
      --profile-digest "$pd" --material-digest "$md" --new-id "$new_id" \
      --op-id "$(uuid 401)" --revision-id "$(uuid 402)" --actor-id "$(uuid 100)" \
      > "$RUNNER_TEMP/reply-$run.json" 2>>"$LOG"
  fi
  t1=$(date +%s%N)
  echo "$run $(( (t1 - t0) / 1000000 ))" >> "$WALLS"
  {
    grep -o '"outcome"[^,}]*' "$RUNNER_TEMP/reply-$run.json" || echo "outcome missing"
    grep -o '"layer_count"[^,}]*' "$RUNNER_TEMP/reply-$run.json" || echo "layer_count missing"
  } >> "$LOG"
done

# --- medians per (call, phase) over the three runs, and the share of the call ---
grep '^S1_PHASE' "$LOG" | awk '{
  for (i = 2; i <= NF; i++) { split($i, kv, "="); v[kv[1]] = kv[2] }
  printf "%s %s %s\n", v["call"], v["phase"], v["seconds"]
  split("", v)
}' | sort -k1,1n -k2,2 -k3,3g | awk '{ k = $1 " " $2; c[k]++; if (c[k] == 2) print $1, $2, $3 }' |
  awk '{
    sum[$1] += $3
    rows[NR] = $0
  } END {
    for (i = 1; i <= NR; i++) {
      split(rows[i], f, " ")
      printf "S1_MEDIAN call=%s phase=%s seconds=%s pct=%.1f\n", f[1], f[2], f[3], 100 * f[3] / sum[f[1]]
    }
  }' | tee -a "$LOG"

mw=$(grep -E '^[123] ' "$WALLS" | awk '{ print $2 }' | sort -g | sed -n 2p)
echo "S1_WALL_MEDIAN_MS profile=$profile ms=$mw" | tee -a "$LOG"
echo "S1_DRIVER_OK profile=$profile" | tee -a "$LOG"
