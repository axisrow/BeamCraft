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
# In the run named by PARITY_FAKE_DIFFER_RUN the plate is 20x80: a recording whose
# runs differ in what they show. In the run named by PARITY_FAKE_SPECK_RUN one
# background pixel is repainted: a recording whose runs differ in bytes and pixels
# only, the measured silhouette being the same.
cat >"$BIN/beamcraft-ui" <<'SHIM'
#!/usr/bin/env bash
set -u
width= height= store= shot= window= previous=
for arg in "$@"; do
	case $previous in
	--width) width=$arg ;;
	--height) height=$arg ;;
	--store) store=$arg ;;
	--screenshot) shot=$arg ;;
	--window-shot) window=$arg ;;
	esac
	previous=$arg
done
read -r w h <<<"${PARITY_FAKE_PLATE:-20 60}"
case $store in
*"/run-${PARITY_FAKE_DIFFER_RUN:-none}/"*) read -r w h <<<"20 80" ;;
esac
speck=
case $store in
*"/run-${PARITY_FAKE_SPECK_RUN:-none}/"*) speck=',drawbox=x=5:y=5:w=1:h=1:color=0x101010:t=fill' ;;
esac
width=${width:-320}
height=${height:-240}
draw() {
	[ ! -e "$1" ] || {
		echo '{"outcome":"rejected","message":"the output file exists"}'
		exit 2
	}
	local x=$((width / 2 - w / 2)) y=$((height / 2 - h / 2))
	ffmpeg -v error -y -f lavfi -i "color=c=0xEEF2F6:s=${width}x${height}" \
		-vf "format=rgb24,drawbox=x=$x:y=$y:w=$w:h=$h:color=0xD02020:t=fill$speck" -frames:v 1 "$1"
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
jq '.checkpoints[0].caption = "Edited."' "$TMP/only-a.json" >"$TMP/edited.json"
jq '.reference.sha256 = "0000000000000000000000000000000000000000000000000000000000000000"' \
	"$TMP/only-a.json" >"$TMP/other-digest.json"
jq '.id = "another-manifest"' "$TMP/only-a.json" >"$TMP/another.json"
jq '.checkpoints = []' "$TMP/only-a.json" >"$TMP/none.json"

# record <manifest> <out dir> [extra arguments] [PARITY_* in the environment]: output in
# $OUT, exit code in $CODE. The third argument is absent or one option: split on purpose.
# shellcheck disable=SC2086
record() {
	OUT=$(bash "$PARITY" record "$1" --ui "$BIN/beamcraft-ui" --cli "$BIN/beamcraft" --out "$2" ${3:-} 2>&1)
	CODE=$?
}

# compare <manifest> <out dir> <native dir or ->: output in $OUT, exit code in $CODE.
# $EXTRA holds further options, if any.
# shellcheck disable=SC2086
compare() {
	NATIVE=
	EXTRA=${EXTRA:-}
	[ "$3" = - ] || NATIVE="--native $3"
	OUT=$(bash "$PARITY" compare "$1" --clip "$CLIP" --out "$2" $NATIVE $EXTRA 2>&1)
	CODE=$?
	EXTRA=
}

size_of() {
	ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$1" | tr ',' 'x'
}

# paired <manifest name>: records $TMP/<name>.json into $TMP/rec-<name> once. A ledger
# is bound to the exact manifest file it was recorded from.
paired() {
	local dir=$TMP/rec-$1
	[ -d "$dir" ] || bash "$PARITY" record "$TMP/$1.json" --ui "$BIN/beamcraft-ui" \
		--cli "$BIN/beamcraft" --out "$dir" >/dev/null 2>&1 || {
		echo "FAIL could not record $1"
		FAILED=1
	}
}

# tamper <filter on the ledger>: a copy of the recording of only-a.json in $TMP/tamper,
# its ledger changed by the filter.
tamper() {
	rm -rf "$TMP/tamper"
	cp -R "$TMP/rec-only-a" "$TMP/tamper"
	jq "$1" "$TMP/tamper/ledger.json" >"$TMP/tamper/.edited" && mv "$TMP/tamper/.edited" "$TMP/tamper/ledger.json"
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
record "$TMP/full.json" "$TMP/rec-full"
assert_eq "$CODE" "0" "record exit code"
assert_contains "$OUT" "recorded 3 frames in 3 runs from manifest parity-test" "record summary"
assert_contains "$OUT" "not a person's time" "record names its clock"
assert_eq "$(jq '.runs | length' "$TMP/rec-full/ledger.json")" "3" "three runs in the ledger"
assert_eq "$(jq -r '[.runs[].checkpoints[].id] | unique | join("")' "$TMP/rec-full/ledger.json")" "grow-a" "only the checkpoint with a recipe is recorded"
assert_eq "$(jq '[.runs[].checkpoints[].sha256] | unique | length' "$TMP/rec-full/ledger.json")" "1" "the three frames are byte-identical"
assert_eq "$(jq '[.runs[].checkpoints[] | select(.window != null)] | length' "$TMP/rec-full/ledger.json")" "0" "no window picture without --window"
assert_eq "$(jq '.clock' "$TMP/rec-full/ledger.json")" '"machine"' "the ledger names its clock"
assert_eq "$(jq -r '[.runs[].checkpoints[].lit_pixels] | unique | join("")' "$TMP/rec-full/ledger.json")" "1200" "the ledger carries the reply's lit_pixels"
assert_eq "$(jq -r '.manifest_sha256' "$TMP/rec-full/ledger.json")" "$(shasum -a 256 "$TMP/full.json" | cut -d' ' -f1)" "the ledger digests the manifest it recorded"
assert_eq "$(jq -r '.binaries.ui.sha256' "$TMP/rec-full/ledger.json")" "$(shasum -a 256 "$BIN/beamcraft-ui" | cut -d' ' -f1)" "the ledger digests the window binary"
assert_eq "$(grep -c "BEAMCRAFT_CONFIG_DIR=$TMP/rec-full/run-1/config" "$PARITY_LOG")" "2" "run 1 children see run 1's configuration directory"
assert_eq "$(grep -c "BEAMCRAFT_CONFIG_DIR=$TMP/rec-full/run-3/config" "$PARITY_LOG")" "2" "run 3 children see run 3's configuration directory"
assert_lacks "$(cat "$PARITY_LOG")" "unset" "no child runs without a configuration directory"
assert_eq "$(cat "$TMP/rec-full/run-1/models/parity frame/plate" "$TMP/rec-full/run-2/models/parity frame/plate" "$TMP/rec-full/run-3/models/parity frame/plate" | sort -u | tr '\n' ';')" "175 540;" "{store} named each run's own project"

## 3. record --window adds the window's own picture to every run.
record "$TMP/full.json" "$TMP/rec-window" "--window"
assert_eq "$CODE" "0" "record with --window exit code"
assert_eq "$(jq '[.runs[].checkpoints[] | select(.window != null)] | length' "$TMP/rec-window/ledger.json")" "3" "the ledger names a window picture in each run"
assert_eq "$(size_of "$TMP/rec-window/run-2/grow-a.window.png")" "320x240" "the window picture exists in run 2"

## 4. record refuses an existing output directory, a binary it cannot run and an id that
# is not a file name.
record "$TMP/full.json" "$TMP/rec-full"
assert_eq "$CODE" "2" "existing output directory exit code"
assert_contains "$OUT" "the output directory exists" "existing output directory names it"
: >"$BIN/not-a-program"
OUT=$(bash "$PARITY" record "$TMP/full.json" --ui "$BIN/not-a-program" --cli "$BIN/beamcraft" --out "$TMP/rec-none" 2>&1)
assert_eq "$?" "2" "non-executable binary exit code"
assert_contains "$OUT" "is not executable" "non-executable binary names it"
jq '.checkpoints[0].id = "../escape"' "$TMP/only-a.json" >"$TMP/escape.json"
OUT=$(bash "$PARITY" record "$TMP/escape.json" --ui "$BIN/beamcraft-ui" --cli "$BIN/beamcraft" --out "$TMP/rec-escape" 2>&1)
assert_eq "$?" "2" "id outside its directory exit code"
assert_contains "$OUT" "checkpoint id is not a file name: ../escape" "the id is named"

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
assert_contains "$OUT" "- Ledger: none supplied" "no ledger is reported as none"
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
compare "$TMP/full.json" "$TMP/cmp-full" "$TMP/rec-full"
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

## 9. compare a manifest whose one checkpoint passes: exit 0, and still no parity. The
# ledger is reported bound; with the binaries named, they are matched to the ledger.
paired only-a
compare "$TMP/only-a.json" "$TMP/cmp-a" "$TMP/rec-only-a"
assert_eq "$CODE" "0" "passing manifest exit code"
assert_contains "$OUT" "Viewport verdict: **pass**" "the viewport verdict is pass"
assert_contains "$OUT" "Parity: not issued by this tool" "a passing viewport is still not parity"
assert_contains "$OUT" "- Ledger: **bound** to manifest $(shasum -a 256 "$TMP/only-a.json" | cut -c1-12), window binary $(shasum -a 256 "$BIN/beamcraft-ui" | cut -c1-12) (not re-verified) and CLI $(shasum -a 256 "$BIN/beamcraft" | cut -c1-12) (not re-verified)" "the ledger names what it is bound to"
EXTRA="--ui $BIN/beamcraft-ui --cli $BIN/beamcraft"
compare "$TMP/only-a.json" "$TMP/cmp-bound" "$TMP/rec-only-a"
assert_eq "$CODE" "0" "passing manifest with the binaries named"
assert_contains "$OUT" "(re-verified) and CLI $(shasum -a 256 "$BIN/beamcraft" | cut -c1-12) (re-verified)" "both binaries are matched to the ledger"

## 10. Recordings whose runs differ. One background pixel of run 3 repainted: every
# silhouette still passes, so the failure comes from the run difference alone. Then a
# run 3 that drew another plate.
rm -rf "$TMP/rec-speck"
OUT=$(PARITY_FAKE_SPECK_RUN=3 bash "$PARITY" record "$TMP/only-a.json" --ui "$BIN/beamcraft-ui" --cli "$BIN/beamcraft" --out "$TMP/rec-speck" 2>&1)
assert_eq "$?" "0" "record of the speckled run"
compare "$TMP/only-a.json" "$TMP/cmp-speck" "$TMP/rec-speck"
assert_eq "$CODE" "1" "speckled run exit code"
assert_contains "$OUT" "Runs: **differ** — runs differ: checkpoint grow-a, 1 pixels differ between run 1 and run 3" "the speckled run is filed as differ"
assert_contains "$OUT" "Viewport verdict: **fail**" "a run difference fails the manifest"
assert_eq "$(jq -r '[.checkpoints[0].status, .runs.status] | join(" ")' "$TMP/cmp-speck/report.json")" "pass differ" "the checkpoint passes and the runs differ"
rm -rf "$TMP/rec-differ"
OUT=$(PARITY_FAKE_DIFFER_RUN=3 bash "$PARITY" record "$TMP/only-a.json" --ui "$BIN/beamcraft-ui" --cli "$BIN/beamcraft" --out "$TMP/rec-differ" 2>&1)
assert_eq "$?" "0" "record of differing runs"
compare "$TMP/only-a.json" "$TMP/cmp-tampered" "$TMP/rec-differ"
assert_eq "$CODE" "1" "differing runs exit code"
assert_contains "$OUT" "Runs: **differ** — runs differ: checkpoint grow-a, 400 pixels differ between run 1 and run 3" "the differing run and its pixel count"
assert_contains "$OUT" "Viewport verdict: **fail**" "differing runs fail the manifest"

## 11. Native frames of the wrong proportions in every run fail, by the tolerance.
OUT=$(PARITY_FAKE_PLATE="20 80" bash "$PARITY" record "$TMP/only-a.json" --ui "$BIN/beamcraft-ui" --cli "$BIN/beamcraft" --out "$TMP/rec-wide" 2>&1)
assert_eq "$?" "0" "record of the wrong proportions"
compare "$TMP/only-a.json" "$TMP/cmp-wide" "$TMP/rec-wide"
assert_eq "$CODE" "1" "wrong proportions exit code"
assert_contains "$OUT" "| 20×80, aspect 4," "the proportions are reported"
assert_contains "$OUT" "| 33.3% |" "the difference is reported"
assert_contains "$OUT" "**fail** — the native silhouette's aspect differs from the reference's by more than the tolerated 2%" "the failing reason"

## 12. With alignment limits, the right shape in the wrong place fails.
paired aligned
compare "$TMP/aligned.json" "$TMP/cmp-aligned" "$TMP/rec-aligned"
assert_eq "$CODE" "1" "misaligned exit code"
assert_contains "$OUT" "**fail** — the native silhouette is off the reference's centre or scale by more than the declared align limits" "the alignment reason"

## 13. Keys and areas that cannot measure are HOLD, never a pass and never a zero.
paired empty-key
paired tight-roi
compare "$TMP/empty-key.json" "$TMP/cmp-key" "$TMP/rec-empty-key"
assert_eq "$CODE" "2" "empty key exit code"
assert_contains "$OUT" "**hold** — the key matches nothing in frame 30" "an empty key in the reference"
compare "$TMP/tight-roi.json" "$TMP/cmp-roi" "$TMP/rec-tight-roi"
assert_eq "$CODE" "2" "roi at the silhouette's border exit code"
assert_contains "$OUT" "reaches the border of the measured area" "a silhouette cut by its area"

## 14. The roi matters: without it the orange block widens the reference box, while the
# 2-pixel line never does (case 9 passed with the line inside the roi and ignored).
paired no-roi
compare "$TMP/no-roi.json" "$TMP/cmp-no-roi" "$TMP/rec-no-roi"
assert_eq "$CODE" "1" "no roi exit code"
assert_contains "$OUT" "| 130×170, aspect 1.31" "the block outside the plate is measured without a roi"

## 15. Ledgers that cannot carry the comparison.
rm -rf "$TMP/rec-two"
record "$TMP/only-a.json" "$TMP/rec-two" "--runs 2"
compare "$TMP/only-a.json" "$TMP/cmp-two" "$TMP/rec-two"
assert_eq "$CODE" "2" "two runs exit code"
assert_contains "$OUT" "the ledger holds 2 runs; 3 are required" "two runs are named"
tamper '.runs[1].checkpoints = []'
compare "$TMP/only-a.json" "$TMP/cmp-no-frame" "$TMP/tamper"
assert_eq "$CODE" "2" "run without the checkpoint exit code"
assert_contains "$OUT" "the runs do not hold the same checkpoints: run 1 holds grow-a; run 2 holds ; run 3 holds grow-a" "the runs and their checkpoints are named"
OUT=$(bash "$PARITY" compare "$TMP/only-a.json" --clip "$CLIP" --out "$TMP/cmp-no-ledger" --native "$TMP" 2>&1)
assert_eq "$?" "2" "directory without a ledger exit code"
assert_contains "$OUT" "no ledger.json under $TMP: record first" "a directory without a ledger"
OUT=$(bash "$PARITY" compare "$TMP/another.json" --clip "$CLIP" --out "$TMP/cmp-another" --native "$TMP/rec-only-a" 2>&1)
assert_eq "$?" "2" "another manifest's ledger exit code"
assert_contains "$OUT" "the ledger belongs to manifest parity-test, not to another-manifest" "a ledger of another manifest"
paired only-b
compare "$TMP/only-b.json" "$TMP/cmp-empty" "$TMP/rec-only-b"
assert_eq "$CODE" "2" "empty ledger exit code"
assert_contains "$OUT" "Runs: **empty** — the ledger holds no frame" "a ledger without frames"

## 16. A report is never overwritten, and a manifest without checkpoints is refused.
compare "$TMP/only-a.json" "$TMP/cmp-again" "$TMP/rec-only-a"
assert_eq "$CODE" "0" "first report exit code"
compare "$TMP/only-a.json" "$TMP/cmp-again" "$TMP/rec-only-a"
assert_eq "$CODE" "2" "second report exit code"
assert_contains "$OUT" "a report already exists" "the existing report is named"
OUT=$(bash "$PARITY" compare "$TMP/none.json" --clip "$CLIP" --out "$TMP/cmp-none" 2>&1)
assert_eq "$?" "2" "no checkpoint exit code"
assert_contains "$OUT" "the manifest declares no checkpoint" "an empty manifest"

## 17. The ledger is not trusted. Each edited ledger is a HOLD for every checkpoint:
# no score, no "identical", whatever the frames it points at would have earned.
rejected() { # rejected <label> <message the report must carry>
	assert_eq "$CODE" "2" "$1 exit code"
	assert_contains "$OUT" "Runs: **hold** — the ledger is not bound: $2" "$1 is reported"
	assert_contains "$OUT" "**hold** — ledger: $2" "$1 holds every checkpoint"
	assert_contains "$OUT" "Viewport verdict: **hold**" "$1 verdict"
	assert_lacks "$OUT" "**pass**" "$1 scores nothing"
	assert_lacks "$OUT" "**identical**" "$1 reports no identical runs"
	assert_lacks "$OUT" "jq: " "$1 leaves no jq error"
}
tamper '.runs[1].checkpoints[0].png = "run-1/grow-a.png" | .runs[2].checkpoints[0].png = "run-1/grow-a.png"'
compare "$TMP/only-a.json" "$TMP/cmp-redirected" "$TMP/tamper"
rejected "redirected runs" "run 2 names run-1/grow-a.png for checkpoint grow-a; expected run-2/grow-a.png"
rm "$TMP/tamper/run-2/grow-a.png" "$TMP/tamper/run-3/grow-a.png"
compare "$TMP/only-a.json" "$TMP/cmp-redirected-gone" "$TMP/tamper"
rejected "redirected runs and missing frames" "run 2 names run-1/grow-a.png for checkpoint grow-a; expected run-2/grow-a.png"
tamper '.runs[1].checkpoints = [] | .runs[2].checkpoints = []'
compare "$TMP/only-a.json" "$TMP/cmp-vanished" "$TMP/tamper"
rejected "runs emptied by hand" "the runs do not hold the same checkpoints: run 1 holds grow-a; run 2 holds ; run 3 holds"
tamper ".runs[0].checkpoints[0].sha256 = \"$SHA\""
compare "$TMP/only-a.json" "$TMP/cmp-fake-digest" "$TMP/tamper"
rejected "a rewritten digest" "the frame run-1/grow-a.png on disk does not match the ledger's digest (ledger ${SHA:0:12},"
tamper '.runs[1].run = 1'
compare "$TMP/only-a.json" "$TMP/cmp-twice-run" "$TMP/tamper"
rejected "two runs numbered 1" "the ledger run numbers are 1, 1, 3: expected 1 to 3"
tamper '.runs = [.runs[0], .runs[2]]'
compare "$TMP/only-a.json" "$TMP/cmp-gap" "$TMP/tamper"
rejected "a missing run number" "the ledger run numbers are 1, 3: expected 1 to 2"
tamper '.runs |= map(.checkpoints += [.checkpoints[0]])'
compare "$TMP/only-a.json" "$TMP/cmp-twice" "$TMP/tamper"
rejected "a checkpoint twice" "run 1 names one checkpoint twice"
tamper '.runs |= map(.checkpoints[0].id = "../escape")'
compare "$TMP/only-a.json" "$TMP/cmp-escape" "$TMP/tamper"
rejected "an id outside its directory" "checkpoint id is not a file name: ../escape"
tamper '.runs[0].checkpoints[0].window = "run-2/grow-a.window.png"'
compare "$TMP/only-a.json" "$TMP/cmp-window" "$TMP/tamper"
rejected "a window picture outside its run" "the ledger names a window picture outside the directory of its run"
tamper 'del(.manifest_sha256)'
compare "$TMP/only-a.json" "$TMP/cmp-unbound" "$TMP/tamper"
rejected "a ledger without a manifest digest" "the ledger names no manifest digest: record again with this harness"
compare "$TMP/edited.json" "$TMP/cmp-edited" "$TMP/rec-only-a"
rejected "a manifest edited after the recording" "the manifest changed since the recording (recorded $(shasum -a 256 "$TMP/only-a.json" | cut -c1-12), now $(shasum -a 256 "$TMP/edited.json" | cut -c1-12)): record again"
tamper 'del(.schema)'
compare "$TMP/only-a.json" "$TMP/cmp-schema" "$TMP/tamper"
rejected "a ledger without its schema" "the ledger schema is missing, not 1"
cp "$TMP/tamper/ledger.json" "$TMP/tamper/.aside"
printf '{' >"$TMP/tamper/ledger.json"
compare "$TMP/only-a.json" "$TMP/cmp-unreadable" "$TMP/tamper"
rejected "an unreadable ledger" "the ledger is not readable as a recording of this harness"
EXTRA="--ui $BIN/beamcraft"
compare "$TMP/only-a.json" "$TMP/cmp-other-binary" "$TMP/rec-only-a"
rejected "another binary named" "the window binary at $BIN/beamcraft is not the one that recorded (ledger"

## 18. jq compatibility. jq 1.7 refuses a bare operation or a control keyword as the
# value of an object where jq 1.8 accepts it, so the scripts carry neither; and the whole
# suite runs once more under the system jq when it is another program than the first one.
lint=$(grep -nE ":[ ]*[^(){},'\"]*[)A-Za-z0-9_\]] [-+*/%] [.(A-Za-z0-9_\$]|:[ ]+(if|try|reduce|foreach|def)[ (]" \
	"$PARITY" "$ROOT/test-parity.sh" |
	grep -vE '^[^:]+:[0-9]+:[[:space:]]*#|def [a-zA-Z_]+: (if|try|reduce|foreach)' || true)
assert_eq "$lint" "" "no object value carries a bare operation or keyword"
if [ "${PARITY_INNER:-}" != 1 ] && [ -x /usr/bin/jq ] && ! cmp -s /usr/bin/jq "$(command -v jq)"; then
	mkdir -p "$TMP/sysjq"
	ln -s /usr/bin/jq "$TMP/sysjq/jq"
	SYSJQ=$(/usr/bin/jq --version)
	OUT=$(PATH="$TMP/sysjq:$PATH" PARITY_INNER=1 bash "$ROOT/test-parity.sh" 2>&1)
	assert_eq "$?" "0" "the suite passes under the system jq ($SYSJQ)"
	assert_contains "$OUT" "parity tests passed." "the run under the system jq reports a pass"
fi

# broken <name> <sed expression> <least failed assertions> <what the mutation removes>:
# runs this suite against a copy of the tool with the mutation applied. The copy lives
# beside a copy of this file, so the copy finds the mutated tool where it expects it.
broken() {
	local dir=$TMP/broken-$1 failed
	mkdir -p "$dir"
	cp "$ROOT/test-parity.sh" "$dir/"
	sed -e "$2" "$PARITY" >"$dir/parity.sh"
	failed=$(PARITY_INNER=1 bash "$dir/test-parity.sh" 2>&1 | grep -c '^FAIL ')
	assert_between "$failed" "$3" 100000 "mutation $1 ($4) fails the suite"
}

## 19. The suite fails when the tool is broken. The suite is run against a copy of the
# tool with each mutation applied and must fail. A mutation whose pattern no longer
# matches leaves the copy whole, the suite passes, and the assertion fails: the mutations
# cannot go stale quietly. The runs against the copies do not mutate in turn.
# shellcheck disable=SC2016
if [ "${PARITY_INNER:-}" != 1 ]; then
	broken no-digest 's|"$(sha256 "$clip")" != "$want_sha"|false|' 20 "the clip's digest is checked"
	broken hold-is-pass 's|verdict=hold|verdict=pass|' 1 "a hold is never reported as a pass"
	broken no-smoothing "s|boxblur=luma_radius=5:luma_power=1,geq=lum=.if(gte(lum(X,Y),128),255,0).||" 20 "thin lines are smoothed away"
	broken frames-unchecked 's# != ..recorded.# == "$sha"#' 1 "every frame is matched to the digest the ledger wrote down"
	broken any-path 's#def bad_png(\$r): (.*)#def bad_png($r): false#' 1 "a frame must sit at the path of its run"
	broken manifest-unbound 's#elif \$l\.manifest_sha256 != \$msha then#elif false then#' 1 "the manifest must be the one that was recorded"
	broken differ-filed-as-hold 's|runs_status=differ|runs_status=incomplete|' 1 "a run difference is filed as differ, never as a hold"
fi

if [ "$FAILED" -ne 0 ]; then
	echo 'parity tests failed.'
	exit 1
fi
echo 'parity tests passed.'
