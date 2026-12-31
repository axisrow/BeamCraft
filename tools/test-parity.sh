#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Tests for tools/parity.sh, after the test-pr-overlap.sh precedent: a synthetic clip,
# fake `beamcraft` and `beamcraft-ui` binaries and generated manifests drive the real
# script. Nothing of any real reference clip is here; ffmpeg draws every picture.

set -u

ROOT=$(cd "$(dirname "$0")" && pwd)
PARITY=$ROOT/parity.sh
command -v ffmpeg >/dev/null 2>&1 || {
	echo 'ffmpeg is required (on Ubuntu: apt-get install ffmpeg)'
	exit 1
}
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
FAILED=0
BIN=$TMP/bin
mkdir -p "$BIN"
export PATH="$BIN:$PATH"
export PARITY_LOG=$TMP/cli.log

# assert_eq <got> <want> <label>
assert_eq() {
	[ "$1" = "$2" ] || {
		echo "FAIL $3: got '$1', want '$2'"
		FAILED=1
	}
}

# assert_contains <haystack> <needle> <label>
assert_contains() {
	case $1 in
	*"$2"*) ;;
	*) echo "FAIL $3: output is missing '$2'"; FAILED=1 ;;
	esac
}

assert_lacks() {
	case $1 in
	*"$2"*)
		echo "FAIL $3: output unexpectedly contains '$2'"
		FAILED=1
		;;
	esac
}

# assert_between <got> <low> <high> <label>
assert_between() {
	[ "$2" -le "$1" ] && [ "$1" -le "$3" ] || {
		echo "FAIL $4: got '$1', want '$2' to '$3'"
		FAILED=1
	}
}

# A two-second clip at 60 fps: a light field, an orange plate that grows at frame 60,
# a 16-pixel orange block away from it and a 2-pixel orange line beside it, inside the
# plate's measured area. The plate is 40x120 at frame 30 and 40x200 at frame 90.
draw='drawbox=x=10:y=10:w=16:h=16:color=0x7D532C:t=fill,drawbox=x=60:y=150:w=36:h=2:color=0x7D532C:t=fill,drawbox=x=100:y=60:w=40:h=120:color=0x7D532C:t=fill:enable=lt(n\,60),drawbox=x=100:y=20:w=40:h=200:color=0x7D532C:t=fill:enable=gte(n\,60)'
ffmpeg -v error -y -f lavfi -i 'color=c=0xEEF2F6:s=320x240:r=60:d=2' -vf "$draw" \
	-c:v ffv1 -pix_fmt bgr0 -level 3 "$TMP/clip.mkv" || {
	echo 'could not draw the clip'
	exit 1
}
# The same pictures for three seconds: other bytes, so not the file the manifest names.
ffmpeg -v error -y -f lavfi -i 'color=c=0xEEF2F6:s=320x240:r=60:d=3' -vf "$draw" \
	-c:v ffv1 -pix_fmt bgr0 -level 3 "$TMP/other.mkv" || {
	echo 'could not draw the other clip'
	exit 1
}
CLIP=$TMP/clip.mkv
SHA=$(shasum -a 256 "$CLIP" | cut -d' ' -f1)

# The stand-in CLI: `create-project` answers the path the harness must substitute,
# `create-plate` leaves its size in the store, a `--refuse` argument refuses the line.
cat >"$BIN/beamcraft" <<'SHIM'
#!/usr/bin/env bash
set -u
command=$1
shift
echo "$command BEAMCRAFT_CONFIG_DIR=${BEAMCRAFT_CONFIG_DIR:-unset}" >>"${PARITY_LOG:-/dev/null}"
for arg in "$@"; do
	if [ "$arg" = --refuse ]; then
		echo '{"outcome":"rejected","message":"refused by the fixture"}'
		exit 2
	fi
done
store= parent= name= width= length= previous=
for arg in "$@"; do
	case $previous in
	--store) store=$arg ;;
	--parent) parent=$arg ;;
	--name) name=$arg ;;
	--width) width=$arg ;;
	--length) length=$arg ;;
	esac
	previous=$arg
done
case $command in
create-project)
	mkdir -p "$parent/$name"
	echo "{\"outcome\":\"project_created\",\"project\":{\"path\":\"$parent/$name\"}}"
	;;
create-plate)
	echo "$width $length" >"$store/plate"
	echo '{"outcome":"ok"}'
	;;
*) echo '{"outcome":"ok"}' ;;
esac
SHIM

# The stand-in window binary: one picture with a red plate of PARITY_FAKE_PLATE
# ("width height" in pixels, 20x60 unless set) in the middle, and the summary JSON.
cat >"$BIN/beamcraft-ui" <<'SHIM'
#!/usr/bin/env bash
set -u
width= height= shot= window= previous=
for arg in "$@"; do
	case $previous in
	--width) width=$arg ;;
	--height) height=$arg ;;
	--screenshot) shot=$arg ;;
	--window-shot) window=$arg ;;
	esac
	previous=$arg
done
read -r w h <<<"${PARITY_FAKE_PLATE:-20 60}"
width=${width:-320}
height=${height:-240}
draw() {
	[ ! -e "$1" ] || {
		echo '{"outcome":"rejected","message":"the output file exists"}'
		exit 2
	}
	local x=$((width / 2 - w / 2)) y=$((height / 2 - h / 2))
	ffmpeg -v error -y -f lavfi -i "color=c=0xEEF2F6:s=${width}x${height}" \
		-vf "drawbox=x=$x:y=$y:w=$w:h=$h:color=0xD02020:t=fill" -frames:v 1 "$1"
}
if [ -n "$shot" ]; then
	draw "$shot"
	echo "{\"outcome\":\"screenshot_saved\",\"width\":$width,\"height\":$height,\"lit_pixels\":$((w * h))}"
fi
if [ -n "$window" ]; then
	draw "$window"
fi
SHIM
chmod +x "$BIN/beamcraft" "$BIN/beamcraft-ui"

KEY_REF='{"r":[100,200],"g":[60,140],"b":[20,90],"r_minus_b":[70,255]}'
KEY_NATIVE='{"r":[200,255],"g":[0,80],"b":[0,80]}'
RECIPE='[["create-project","--parent","{lab}/models","--name","parity frame","--config-dir","{config}"],["create-plate","--store","{store}","--width","175","--length","540"]]'

# manifest <file> <checkpoints>: the synthetic manifest with the clip's digest.
manifest() {
	jq -n --arg sha "$SHA" --argjson cps "$2" '{schema: 1, id: "parity-test",
		reference: {sha256: $sha, fps: 60, size: [320, 240]}, checkpoints: $cps}' >"$1"
}

# grow_a <override>: the comparable checkpoint with the override's fields merged in.
grow_a() {
	jq -cn --arg kref "$KEY_REF" --arg knative "$KEY_NATIVE" --arg recipe "$RECIPE" --argjson over "${1:-{\}}" '
		{id: "grow-a", frame: 30, caption: "Grow.", viewport: [0, 0, 320, 240],
		 measure: {key: ($kref | fromjson), roi: [60, 0, 200, 240], tolerance: 0.02},
		 native: {recipe: ($recipe | fromjson), pose: {width: 320, height: 240}, key: ($knative | fromjson)}}
		* $over'
}
GROW_B=$(jq -cn --arg kref "$KEY_REF" '{id: "grow-b", frame: 90, caption: "Grown.", viewport: [0, 0, 320, 240],
	measure: {key: ($kref | fromjson), roi: [60, 0, 200, 240], tolerance: 0.02}, native: {hold: "not modelled yet"}}')
BEYOND='{"id":"beyond","frame":500,"caption":"Later.","viewport":[0,0,320,240],"native":{"hold":"later"}}'
BARE='{"id":"bare","frame":10,"caption":"Bare.","viewport":[0,0,320,240]}'
REFUSED='[["create-project","--parent","{lab}/models","--name","parity frame","--config-dir","{config}"],["create-plate","--store","{store}","--width","175","--length","540","--refuse"]]'
manifest "$TMP/full.json" "[$(grow_a),$GROW_B,$BEYOND,$BARE]"
manifest "$TMP/only-a.json" "[$(grow_a)]"
manifest "$TMP/only-b.json" "[$GROW_B]"
manifest "$TMP/empty-key.json" "[$(grow_a '{"measure":{"key":{"r":[0,5],"g":[0,5],"b":[0,5]}}}')]"
manifest "$TMP/tight-roi.json" "[$(grow_a '{"measure":{"roi":[100,60,40,120]}}')]"
manifest "$TMP/no-roi.json" "[$(grow_a '{"measure":{"roi":null}}')]"
manifest "$TMP/aligned.json" "[$(grow_a '{"native":{"align":{"centroid_px":5,"scale":0.05}}}')]"
jq --arg recipe "$REFUSED" '.checkpoints[0].native.recipe = ($recipe | fromjson)' \
	"$TMP/only-a.json" >"$TMP/refused.json"
jq '.reference.sha256 = "0000000000000000000000000000000000000000000000000000000000000000"' \
	"$TMP/only-a.json" >"$TMP/other-digest.json"
jq '.id = "another-manifest"' "$TMP/only-a.json" >"$TMP/another.json"
jq '.checkpoints = []' "$TMP/only-a.json" >"$TMP/none.json"

# record <manifest> <out dir> [extra arguments]: output in $OUT, exit code in $CODE.
# The third argument is absent or one option: it is split on purpose.
# shellcheck disable=SC2086
record() {
	OUT=$(bash "$PARITY" record "$1" --ui "$BIN/beamcraft-ui" --cli "$BIN/beamcraft" --out "$2" ${3:-} 2>&1)
	CODE=$?
}

# compare <manifest> <out dir> <native dir or ->: output in $OUT, exit code in $CODE.
# shellcheck disable=SC2086
compare() {
	NATIVE=
	[ "$3" = - ] || NATIVE="--native $3"
	OUT=$(bash "$PARITY" compare "$1" --clip "$CLIP" --out "$2" $NATIVE 2>&1)
	CODE=$?
}

size_of() {
	ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$1" | tr ',' 'x'
}

# broken <name> <sed expression> <least failed assertions> <what the mutation removes>:
# runs this suite against a copy of the tool with the mutation applied. The copy lives
# beside a copy of this file, so the copy finds the mutated tool where it expects it.
broken() {
	local dir=$TMP/broken-$1 failed
	mkdir -p "$dir"
	cp "$ROOT/test-parity.sh" "$dir/"
	sed -e "$2" "$PARITY" >"$dir/parity.sh"
	failed=$(PARITY_MUTATED=1 bash "$dir/test-parity.sh" 2>&1 | grep -c '^FAIL ')
	assert_between "$failed" "$3" 100000 "mutation $1 ($4) fails the suite"
}

## 1. No arguments and an unknown mode: the usage and exit 2.
OUT=$(bash "$PARITY" 2>&1)
CODE=$?
assert_eq "$CODE" "2" "no arguments exit code"
assert_contains "$OUT" "usage: bash tools/parity.sh record" "no arguments prints the usage"
OUT=$(bash "$PARITY" replay "$TMP/full.json" 2>&1)
assert_eq "$?" "2" "unknown mode exit code"

## 2. record: three runs from empty directories, each frame the same bytes.
: >"$PARITY_LOG"
record "$TMP/full.json" "$TMP/rec"
assert_eq "$CODE" "0" "record exit code"
assert_contains "$OUT" "recorded 3 frames in 3 runs from manifest parity-test" "record summary"
assert_contains "$OUT" "not a person's time" "record names its clock"
assert_eq "$(jq '.runs | length' "$TMP/rec/ledger.json")" "3" "three runs in the ledger"
assert_eq "$(jq -r '[.runs[].checkpoints[].id] | unique | join("")' "$TMP/rec/ledger.json")" "grow-a" "only the checkpoint with a recipe is recorded"
assert_eq "$(jq '[.runs[].checkpoints[].sha256] | unique | length' "$TMP/rec/ledger.json")" "1" "the three frames are byte-identical"
assert_eq "$(jq '[.runs[].checkpoints[] | select(.window != null)] | length' "$TMP/rec/ledger.json")" "0" "no window picture without --window"
assert_eq "$(jq '.clock' "$TMP/rec/ledger.json")" '"machine"' "the ledger names its clock"
assert_eq "$(jq -r '[.runs[].checkpoints[].lit_pixels] | unique | join("")' "$TMP/rec/ledger.json")" "1200" "the ledger carries the reply's lit_pixels"
assert_eq "$(grep -c "BEAMCRAFT_CONFIG_DIR=$TMP/rec/run-1/config" "$PARITY_LOG")" "2" "run 1 children see run 1's configuration directory"
assert_eq "$(grep -c "BEAMCRAFT_CONFIG_DIR=$TMP/rec/run-3/config" "$PARITY_LOG")" "2" "run 3 children see run 3's configuration directory"
assert_lacks "$(cat "$PARITY_LOG")" "unset" "no child runs without a configuration directory"
assert_eq "$(cat "$TMP/rec/run-1/models/parity frame/plate" "$TMP/rec/run-2/models/parity frame/plate" "$TMP/rec/run-3/models/parity frame/plate" | sort -u | tr '\n' ';')" "175 540;" "{store} named each run's own project"
assert_eq "$(jq -r '.binaries.ui.sha256' "$TMP/rec/ledger.json")" "$(shasum -a 256 "$BIN/beamcraft-ui" | cut -d' ' -f1)" "the ledger digests the window binary"

## 3. record --window adds the window's own picture to every run.
record "$TMP/full.json" "$TMP/rec-window" "--window"
assert_eq "$CODE" "0" "record with --window exit code"
assert_eq "$(jq '[.runs[].checkpoints[] | select(.window != null)] | length' "$TMP/rec-window/ledger.json")" "3" "the ledger names a window picture in each run"
assert_eq "$(size_of "$TMP/rec-window/run-2/grow-a.window.png")" "320x240" "the window picture exists in run 2"

## 4. record refuses an existing output directory and a binary it cannot run.
record "$TMP/full.json" "$TMP/rec"
assert_eq "$CODE" "2" "existing output directory exit code"
assert_contains "$OUT" "the output directory exists" "existing output directory names it"
: >"$BIN/not-a-program"
OUT=$(bash "$PARITY" record "$TMP/full.json" --ui "$BIN/not-a-program" --cli "$BIN/beamcraft" --out "$TMP/rec-none" 2>&1)
assert_eq "$?" "2" "non-executable binary exit code"
assert_contains "$OUT" "is not executable" "non-executable binary names it"

## 5. record stops at a refused recipe line and names the checkpoint and the line.
OUT=$(bash "$PARITY" record "$TMP/refused.json" --ui "$BIN/beamcraft-ui" --cli "$BIN/beamcraft" --out "$TMP/rec-refused" 2>&1)
assert_eq "$?" "2" "refused recipe exit code"
assert_contains "$OUT" "the recipe was refused at checkpoint grow-a, line 1 (create-plate): refused by the fixture" "refused recipe names checkpoint, line and message"
assert_lacks "$OUT" "ledger.json" "a refused recipe leaves no ledger"

## 6. compare without a native recording: HOLD; the reference is still measured.
compare "$TMP/full.json" "$TMP/cmp-plain" -
assert_eq "$CODE" "2" "no native recording exit code"
assert_contains "$OUT" "Reference: **verified**" "the clip's digest and format are verified"
assert_contains "$OUT" "Runs: **absent** — no native recording supplied" "no ledger is reported as absent"
assert_contains "$OUT" "| 40×120, aspect 3," "grow-a's plate is measured"
assert_contains "$OUT" "| — | — | — | **hold** — no native recording supplied" "grow-a is on hold without native frames"
assert_contains "$OUT" "| 40×200, aspect 5," "grow-b's grown plate is measured"
assert_contains "$OUT" "**hold** — native: not modelled yet" "grow-b is on hold for its own reason"
assert_contains "$OUT" "**hold** — frame 500 is not in the clip" "a frame beyond the clip"
assert_contains "$OUT" "**hold** — no measure declared" "a checkpoint without a measure"
assert_contains "$OUT" "Viewport verdict: **hold**" "the viewport verdict is hold"
assert_contains "$OUT" "Parity: not issued by this tool" "no parity verdict is issued"
assert_contains "$OUT" "They are not compared" "no timing verdict"
assert_lacks "$OUT" "**pass**" "nothing passes without native frames"
assert_lacks "$OUT" "jq: " "no jq error"
assert_lacks "$OUT" "ffmpeg" "no ffmpeg message"

## 7. compare without the clip, and with files that are not the authorized original.
OUT=$(bash "$PARITY" compare "$TMP/only-a.json" --clip "$TMP/absent.mkv" --out "$TMP/cmp-absent" 2>&1)
assert_eq "$?" "2" "missing clip exit code"
assert_contains "$OUT" "the authorized original is not at $TMP/absent.mkv" "the missing clip is named"
assert_contains "$OUT" "downloads nothing" "the harness says it fetches nothing"
assert_contains "$OUT" "403" "the harness names the HEAD refusal it does not get around"
assert_lacks "$OUT" "40×120" "nothing is measured without the clip"
OUT=$(bash "$PARITY" compare "$TMP/only-a.json" --clip "$TMP/other.mkv" --out "$TMP/cmp-other" 2>&1)
assert_eq "$?" "2" "other clip exit code"
assert_contains "$OUT" "is not the authorized original: its SHA-256 differs from the manifest" "a clip with another digest"
OUT=$(bash "$PARITY" compare "$TMP/other-digest.json" --clip "$CLIP" --out "$TMP/cmp-digest" 2>&1)
assert_eq "$?" "2" "other digest in the manifest exit code"
assert_contains "$OUT" "SHA-256 differs" "the digest is checked in both directions"
assert_lacks "$OUT" "40×120" "nothing is measured against another digest"

## 8. compare with the recording: grow-a passes, the others stay on hold, so HOLD.
compare "$TMP/full.json" "$TMP/cmp-full" "$TMP/rec"
assert_eq "$CODE" "2" "full manifest exit code"
assert_contains "$OUT" "Runs: **identical** — 3 runs, every recorded frame byte-identical in all of them" "three identical runs"
assert_contains "$OUT" "| 40×120, aspect 3," "the reference plate is measured"
assert_contains "$OUT" "| 20×60, aspect 3," "the native plate is measured"
assert_contains "$OUT" "| 0% | 40, 0, 0.5 | **pass**" "grow-a passes on its proportions"
assert_contains "$OUT" "Viewport verdict: **hold**" "one passing checkpoint is not a passing manifest"
assert_eq "$(jq '[.checkpoints[] | select(.status == "pass")] | length' "$TMP/cmp-full/report.json")" "1" "one passing checkpoint in the report"
assert_eq "$(jq '[.checkpoints[] | select(.status == "hold")] | length' "$TMP/cmp-full/report.json")" "3" "three checkpoints on hold in the report"
assert_eq "$(jq '.runs.status' "$TMP/cmp-full/report.json")" '"identical"' "the report records the runs"
assert_eq "$(size_of "$TMP/cmp-full/side-by-side/grow-a.png")" "640x240" "the side-by-side picture joins the two"
assert_eq "$(size_of "$TMP/cmp-full/overlay/grow-a.png")" "320x240" "the overlay picture blends the two"
assert_eq "$(size_of "$TMP/cmp-full/reference/grow-b.png")" "320x240" "every checkpoint's reference frame is cut out"
assert_lacks "$OUT" "jq: " "no jq error with a recording"
assert_lacks "$OUT" "ffmpeg" "no ffmpeg message with a recording"

## 9. compare a manifest whose one checkpoint passes: exit 0, and still no parity.
compare "$TMP/only-a.json" "$TMP/cmp-a" "$TMP/rec"
assert_eq "$CODE" "0" "passing manifest exit code"
assert_contains "$OUT" "Viewport verdict: **pass**" "the viewport verdict is pass"
assert_contains "$OUT" "Parity: not issued by this tool" "a passing viewport is still not parity"

## 10. A run that differs: a changed third frame fails the manifest and is counted.
PARITY_FAKE_PLATE="20 80" bash "$BIN/beamcraft-ui" --width 320 --height 240 --screenshot "$TMP/changed.png" >/dev/null
cp "$TMP/changed.png" "$TMP/rec/run-3/grow-a.png"
compare "$TMP/only-a.json" "$TMP/cmp-tampered" "$TMP/rec"
assert_eq "$CODE" "1" "differing runs exit code"
assert_contains "$OUT" "pixels differ between run 1 and run 3" "the differing run is named"
assert_eq "$(jq '.runs.differences[0].differing_pixels' "$TMP/cmp-tampered/report.json")" "400" "the differing pixels are counted: 20 by 10 above and below"
assert_contains "$OUT" "Viewport verdict: **fail**" "differing runs fail the manifest"
cp "$TMP/rec/run-1/grow-a.png" "$TMP/rec/run-3/grow-a.png"

## 11. Native frames of the wrong proportions in every run fail, by the tolerance.
OUT=$(PARITY_FAKE_PLATE="20 80" bash "$PARITY" record "$TMP/only-a.json" --ui "$BIN/beamcraft-ui" --cli "$BIN/beamcraft" --out "$TMP/rec-wide" 2>&1)
assert_eq "$?" "0" "record of the wrong proportions"
compare "$TMP/only-a.json" "$TMP/cmp-wide" "$TMP/rec-wide"
assert_eq "$CODE" "1" "wrong proportions exit code"
assert_contains "$OUT" "| 20×80, aspect 4," "the proportions are reported"
assert_contains "$OUT" "| 33.3% |" "the difference is reported"
assert_contains "$OUT" "**fail** — the native silhouette's aspect differs from the reference's by more than the tolerated 2%" "the failing reason"

## 12. With alignment limits, the right shape in the wrong place fails.
compare "$TMP/aligned.json" "$TMP/cmp-aligned" "$TMP/rec"
assert_eq "$CODE" "1" "misaligned exit code"
assert_contains "$OUT" "**fail** — the native silhouette is off the reference's centre or scale by more than the declared align limits" "the alignment reason"

## 13. Keys and areas that cannot measure are HOLD, never a pass and never a zero.
compare "$TMP/empty-key.json" "$TMP/cmp-key" "$TMP/rec"
assert_eq "$CODE" "2" "empty key exit code"
assert_contains "$OUT" "**hold** — the key matches nothing in frame 30" "an empty key in the reference"
compare "$TMP/tight-roi.json" "$TMP/cmp-roi" "$TMP/rec"
assert_eq "$CODE" "2" "roi at the silhouette's border exit code"
assert_contains "$OUT" "reaches the border of the measured area" "a silhouette cut by its area"

## 14. The roi matters: without it the orange block widens the reference box, while the
# 2-pixel line never does (case 9 passed with the line inside the roi and ignored).
compare "$TMP/no-roi.json" "$TMP/cmp-no-roi" "$TMP/rec"
assert_eq "$CODE" "1" "no roi exit code"
assert_contains "$OUT" "| 130×170, aspect 1.31" "the block outside the plate is measured without a roi"

## 15. Ledgers that cannot carry the comparison.
rm -rf "$TMP/rec-two"
record "$TMP/only-a.json" "$TMP/rec-two" "--runs 2"
compare "$TMP/only-a.json" "$TMP/cmp-two" "$TMP/rec-two"
assert_eq "$CODE" "2" "two runs exit code"
assert_contains "$OUT" "the ledger holds 2 runs; 3 are required" "two runs are named"
mv "$TMP/rec/run-2/grow-a.png" "$TMP/aside.png"
compare "$TMP/only-a.json" "$TMP/cmp-missing" "$TMP/rec"
assert_eq "$CODE" "2" "missing frame exit code"
assert_contains "$OUT" "the frame of run 2 is missing: run-2/grow-a.png" "the missing frame is named"
mv "$TMP/aside.png" "$TMP/rec/run-2/grow-a.png"
OUT=$(bash "$PARITY" compare "$TMP/only-a.json" --clip "$CLIP" --out "$TMP/cmp-no-ledger" --native "$TMP" 2>&1)
assert_eq "$?" "2" "directory without a ledger exit code"
assert_contains "$OUT" "no ledger.json under $TMP: record first" "a directory without a ledger"
OUT=$(bash "$PARITY" compare "$TMP/another.json" --clip "$CLIP" --out "$TMP/cmp-another" --native "$TMP/rec" 2>&1)
assert_eq "$?" "2" "another manifest's ledger exit code"
assert_contains "$OUT" "belongs to another manifest" "a ledger of another manifest"
rm -rf "$TMP/rec-empty"
record "$TMP/only-b.json" "$TMP/rec-empty"
compare "$TMP/only-b.json" "$TMP/cmp-empty" "$TMP/rec-empty"
assert_eq "$CODE" "2" "empty ledger exit code"
assert_contains "$OUT" "Runs: **empty** — the ledger holds no frame" "a ledger without frames"

## 16. A report is never overwritten, and a manifest without checkpoints is refused.
compare "$TMP/only-a.json" "$TMP/cmp-again" "$TMP/rec"
assert_eq "$CODE" "0" "first report exit code"
compare "$TMP/only-a.json" "$TMP/cmp-again" "$TMP/rec"
assert_eq "$CODE" "2" "second report exit code"
assert_contains "$OUT" "a report already exists" "the existing report is named"
OUT=$(bash "$PARITY" compare "$TMP/none.json" --clip "$CLIP" --out "$TMP/cmp-none" 2>&1)
assert_eq "$?" "2" "no checkpoint exit code"
assert_contains "$OUT" "the manifest declares no checkpoint" "an empty manifest"

## 17. The suite fails when the tool is broken. The suite is run against a copy of the
# tool with each mutation applied and must fail. A mutation whose pattern no longer
# matches leaves the copy whole, the suite passes, and the assertion fails: the mutations
# cannot go stale quietly. The runs against the copies do not mutate in turn.
# shellcheck disable=SC2016
if [ "${PARITY_MUTATED:-}" != 1 ]; then
	broken no-digest 's|"$(sha256 "$clip")" != "$want_sha"|false|' 20 "the clip's digest is checked"
	broken hold-is-pass 's|verdict=hold|verdict=pass|' 1 "a hold is never reported as a pass"
	broken no-smoothing "s|boxblur=luma_radius=5:luma_power=1,geq=lum=.if(gte(lum(X,Y),128),255,0).||" 20 "thin lines are smoothed away"
	broken ledger-digests 's|sha256 "\$native/\$rel"|echo same|' 1 "the runs are compared by the frames on disk"
fi

if [ "$FAILED" -ne 0 ]; then
	echo 'parity tests failed.'
	exit 1
fi
echo 'parity tests passed.'
