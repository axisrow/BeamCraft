#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Compare an owner-supplied reference clip with the native viewport, checkpoint by
# checkpoint: the aligned recording, the objective comparison and the blocker list of
# fork issue 968 (the acceptance list of issue 947). Nothing here stands in for a person:
# a run is three repeats of the same scripted steps, its clock is labelled `machine`, and
# its seconds are never set against the clip's.
#
# Usage:
#   bash tools/parity.sh record MANIFEST --ui BIN --cli BIN --out DIR [--runs N] [--window]
#   bash tools/parity.sh compare MANIFEST --clip FILE --out DIR [--native DIR]
#
# `record` builds each checkpoint's fixture from the manifest with the real `beamcraft`
# binary and renders the checkpoint through the real `beamcraft-ui` binary, offscreen,
# with the pose the manifest names: the viewport aligned to the reference picture. Every
# run starts from an empty directory. `--window-shot` adds the window's own picture
# (it opens a window on the desktop). The result is a ledger of frames, replies, file
# digests and machine seconds.
#
# `compare` holds the clip against the manifest's SHA-256, cuts every checkpoint's
# viewport out of its exact frame, measures the keyed silhouette in the reference and in
# each native run, writes side-by-side and overlay pictures, and prints a report.
#
# The reference is never committed and never published: the clip and the pictures cut
# from it stay local files. The harness downloads nothing. The attachment host answers
# a HEAD request with 403 by design; a clip that is not at hand is a HOLD, never a reason
# to fetch it another way.
#
# The verdict is about the viewport only (silhouette proportions and repeatable frames).
# It is not parity: task outcomes, controls, action counts, a person's timings,
# cancel, error and reopen, and the owner's eyes stay in the issue.
#
# MANIFEST (JSON):
#   {"schema": 1, "id": "video-947",
#    "reference": {"sha256": "…", "fps": 60, "size": [1920, 1080]},
#    "segments": [{"caption": "…", "from": 600, "to": 899}],        # optional inventory
#    "checkpoints": [{
#      "id": "plate-extended-90",              # also the file name
#      "frame": 690,                           # decoded frame number, from zero
#      "caption": "Pull the plate.",
#      "observed": {},                         # values read from the frame; reported only
#      "viewport": [528, 230, 507, 790],       # x, y, width, height in the video
#      "measure": {
#        "key": {"r": [100, 200], "g": [60, 140], "b": [20, 90], "r_minus_b": [70, 255]},
#                                               # ranges of one surface: r, g, b and the
#                                               # differences r_minus_b, r_minus_g,
#                                               # g_minus_b; every given range must hold
#        "roi": [100, 100, 307, 560],                # optional x, y, width, height
#        "tolerance": 0.1},                          # allowed aspect difference
#      "native": {                             # the native frame, or why there is none
#        "hold": "#965: …",
#        "recipe": [["create-project", …], ["create-member", "--store", "{store}", …]],
#        "pose": {"width": 507, "height": 790, "yaw": 1.0, "pitch": 0.33,
#                 "projection": "perspective", "zoom": 1.6, "pan": "-278,-806"},
#        "key": {"r": [90, 145], "g": [75, 125], "b": [20, 60]},
#        "roi": [100, 100, 307, 560],
#        "align": {"centroid_px": 25, "scale": 0.1}}}]}}
#
# A recipe line is one `beamcraft` invocation. `{store}` is the path `create-project`
# answered, `{lab}` the run's directory, `{config}` its empty configuration directory
# (also `BEAMCRAFT_CONFIG_DIR` for every child) and `{manifest}` the manifest's directory.
# A refused line stops the recording. `align`, when declared, also fails a checkpoint
# whose native silhouette centre or height strays from the reference's.
#
# Exit codes: 0 every checkpoint passed and the runs are identical, 1 a checkpoint or
# the runs differ, 2 HOLD or usage (an input is missing, unverifiable or not modelled).

set -Eeuo pipefail

# A tool that fails without its own message still ends as a labelled HOLD.
trap 'echo "parity: HOLD: a tool failed; its message is above" >&2; exit 2' ERR

EXIT_DIFF=1
EXIT_HOLD=2
RUNS_REQUIRED=3

# die <message>: a HOLD from an input that is missing, unusable or not modelled yet.
die() {
	echo "parity: HOLD: $*" >&2
	exit "$EXIT_HOLD"
}

# need <tool>: names a missing tool instead of failing inside a pipeline.
need() {
	command -v "$1" >/dev/null 2>&1 || die "missing tool: $1"
}

usage() {
	echo 'usage: bash tools/parity.sh record MANIFEST --ui BIN --cli BIN --out DIR [--runs N] [--window]' >&2
	echo '       bash tools/parity.sh compare MANIFEST --clip FILE --out DIR [--native DIR]' >&2
	exit "$EXIT_HOLD"
}

# sha256 <file>
sha256() {
	shasum -a 256 "$1" | cut -d' ' -f1
}

# size_of <picture>: WIDTHxHEIGHT.
size_of() {
	ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$1" |
		tr ',' 'x'
}

# now_s: the wall clock in seconds, for the ledger's machine time.
now_s() {
	perl -MTime::HiRes=time -e 'printf "%.3f", time'
}

# measure <picture> <key> [<roi>]: the bounding box of the pixels that pass every range
# KEY names, inside ROI (both JSON; see the manifest). Lines up to five pixels wide
# (leaders, labels, axes) are smoothed away before the box is taken. Sets M_W, M_H,
# M_CX, M_CY in picture pixels, M_N to the keyed pixel count and M_EDGE to 1 when the
# box reaches the border of the measured area. Returns 1 when nothing is keyed.
measure() {
	local image=$1 key=$2 roi=${3:-} expr chain area out box x1 x2 y1 y2 aw ah rw rh
	expr=$(jq -r '
		{"r": "r(X,Y)", "g": "g(X,Y)", "b": "b(X,Y)", "r_minus_b": "(r(X,Y) - b(X,Y))",
		 "r_minus_g": "(r(X,Y) - g(X,Y))", "g_minus_b": "(g(X,Y) - b(X,Y))"} as $e
		| to_entries | map("between(\($e[.key]), \(.value[0]), \(.value[1]))") | join("*")' <<< "$key") ||
		die "unusable key: $key"
	# An 11-pixel box average, then the majority: lines up to five pixels wide (leaders,
	# labels, axes, with the chroma bleed of a 4:2:0 clip) fall below it, a surface keeps
	# its outline.
	chain="format=gbrp,geq=r='if($expr,255,0)':g='if($expr,255,0)':b='if($expr,255,0)',format=gray,boxblur=luma_radius=5:luma_power=1,geq=lum='if(gte(lum(X,Y),128),255,0)'"
	area=$(size_of "$image") || die "unreadable picture: $image"
	M_ROIX=0
	M_ROIY=0
	if [ -n "$roi" ]; then
		read -r M_ROIX M_ROIY rw rh <<< "$(jq -r '@tsv' <<< "$roi")"
		chain="$chain,crop=$rw:$rh:$M_ROIX:$M_ROIY"
		area="${rw}x${rh}"
	fi
	read -r aw ah <<< "$(printf '%s\n' "$area" | tr 'x' ' ')"
	out=$(ffmpeg -hide_banner -nostats -i "$image" -vf "$chain,format=gray,bbox=min_val=1" \
		-f null - 2>&1) || die "ffmpeg could not measure $image"
	box=$(printf '%s\n' "$out" | grep -oE 'x1:[0-9]+ x2:[0-9]+ y1:[0-9]+ y2:[0-9]+' | tail -n 1 || true)
	[ -n "$box" ] || return 1
	read -r x1 x2 y1 y2 <<< "$(printf '%s\n' "$box" | sed -E 's/[a-z][0-9]://g')"
	M_W=$((x2 - x1 + 1))
	M_H=$((y2 - y1 + 1))
	M_CX=$((x1 + M_W / 2 + M_ROIX))
	M_CY=$((y1 + M_H / 2 + M_ROIY))
	if [ "$x1" = 0 ] || [ "$y1" = 0 ] || [ "$x2" = $((aw - 1)) ] || [ "$y2" = $((ah - 1)) ]; then
		M_EDGE=1
	else
		M_EDGE=0
	fi
	M_N=$(ffmpeg -v error -i "$image" -vf "$chain,format=gray" -f rawvideo -pix_fmt gray - |
		LC_ALL=C tr -d '\000' | wc -c | tr -d ' ') ||
		die "ffmpeg could not count the keyed pixels of $image"
	return 0
}

# differing_pixels <a> <b>: pixels whose brightness differs; -1 when the sizes differ.
differing_pixels() {
	local a=$1 b=$2
	[ "$(size_of "$a")" = "$(size_of "$b")" ] || {
		echo -1
		return
	}
	ffmpeg -v error -i "$a" -i "$b" -lavfi \
		"[0:v]format=gbrp[a];[1:v]format=gbrp[b];[a][b]blend=all_mode=difference,format=gray" \
		-f rawvideo -pix_fmt gray - | LC_ALL=C tr -d '\000' | wc -c | tr -d ' '
}

# composite <reference> <native> <id>: the side-by-side and the half-and-half pictures.
composite() {
	local ref=$1 native=$2 id=$3 w h
	read -r w h <<< "$(printf '%s\n' "$(size_of "$ref")" | tr 'x' ' ')"
	ffmpeg -v error -y -i "$ref" -i "$native" -lavfi \
		"[1:v]scale=$w:$h:flags=lanczos[n];[0:v][n]hstack" \
		-frames:v 1 -update 1 "$out/side-by-side/$id.png" ||
		die "ffmpeg could not compose the side-by-side picture of $id"
	ffmpeg -v error -y -i "$ref" -i "$native" -lavfi \
		"[1:v]scale=$w:$h:flags=lanczos[n];[0:v][n]blend=all_mode=average" \
		-frames:v 1 -update 1 "$out/overlay/$id.png" ||
		die "ffmpeg could not compose the overlay picture of $id"
}

# Arguments of both modes.
[ $# -ge 2 ] || usage
mode=$1
manifest=$2
shift 2
clip=
native=
out=
ui=
cli=
runs=$RUNS_REQUIRED
window=0
while [ $# -gt 0 ]; do
	case $1 in
	--window)
		window=1
		shift
		continue
		;;
	--clip | --native | --out | --ui | --cli | --runs) ;;
	*) usage ;;
	esac
	[ $# -ge 2 ] || usage
	case $1 in
	--clip) clip=$2 ;;
	--native) native=$2 ;;
	--out) out=$2 ;;
	--ui) ui=$2 ;;
	--cli) cli=$2 ;;
	--runs) runs=$2 ;;
	esac
	shift 2
done
[ -f "$manifest" ] || die "manifest not found: $manifest"
need jq
title=$(jq -r '.id' "$manifest") || die "the manifest declares no id"
mdir=$(cd "$(dirname "$manifest")" && pwd)

record() {
	need shasum
	need perl
	[ -n "$ui" ] && [ -n "$cli" ] && [ -n "$out" ] || usage
	[ -x "$ui" ] || die "the beamcraft-ui binary is not executable: $ui"
	[ -x "$cli" ] || die "the beamcraft CLI binary is not executable: $cli"
	case $runs in
	'' | *[!0-9]*) die "--runs takes a whole number" ;;
	esac
	[ "$runs" -ge 1 ] || die "--runs takes a positive number"
	[ ! -e "$out" ] || die "the output directory exists: $out"
	mkdir -p "$out"
	rows=$out/.rows.jsonl
	: > "$rows"
	count=$(jq '.checkpoints | length' "$manifest")
	run=1
	while [ "$run" -le "$runs" ]; do
		lab=$out/run-$run
		cfg=$lab/config
		mkdir -p "$cfg" "$lab/models"
		ci=0
		while [ "$ci" -lt "$count" ]; do
			cp=$(jq -c --argjson i "$ci" '.checkpoints[$i]' "$manifest")
			id=$(jq -r '.id' <<< "$cp")
			recipe=$(jq -c '.native.recipe // empty' <<< "$cp")
			if [ -n "$recipe" ]; then
				record_checkpoint
			fi
			ci=$((ci + 1))
		done
		run=$((run + 1))
	done
	jq -n --arg manifest "$title" --arg ui "$ui" --arg cli "$cli" \
		--arg ui_sha "$(sha256 "$ui")" --arg cli_sha "$(sha256 "$cli")" --argjson count "$runs" \
		--slurpfile rows "$rows" '{schema: 1, manifest: $manifest, clock: "machine",
			binaries: {ui: {path: $ui, sha256: $ui_sha}, cli: {path: $cli, sha256: $cli_sha}},
			runs: [range(1; $count + 1) as $r |
				{run: $r, checkpoints: [$rows[] | select(.run == $r) | del(.run)]}]}' >"$out/ledger.json"
	rm "$rows"
	echo "parity: recorded $(jq '[.runs[].checkpoints[]] | length' "$out/ledger.json") frames in $runs runs from manifest $title"
	echo "parity: clock: machine (scripted steps, no pacing); these seconds are not a person's time"
	echo "parity: ledger: $out/ledger.json"
}

# record_checkpoint: one checkpoint of the current run. Reads `cp`, `recipe`, `id`, `lab`,
# `cfg` and `run`; appends one row to `rows`.
record_checkpoint() {
	local store='' k=0 lines args arg pw ph yaw pitch projection zoom pan background grids
	local png start end elapsed lit window_json
	lines=$(jq 'length' <<< "$recipe")
	while [ "$k" -lt "$lines" ]; do
		args=()
		while IFS= read -r arg; do
			arg=${arg//\{store\}/$store}
			arg=${arg//\{lab\}/$lab}
			arg=${arg//\{config\}/$cfg}
			arg=${arg//\{manifest\}/$mdir}
			args+=("$arg")
		done <<< "$(jq -r ".[$k][]" <<< "$recipe")"
		[ "${#args[@]}" -ge 1 ] || die "checkpoint $id: recipe line $k is empty"
		if ! BEAMCRAFT_CONFIG_DIR=$cfg "$cli" "${args[@]}" >"$lab/.reply" 2>"$lab/.stderr"; then
			die "the recipe was refused at checkpoint $id, line $k (${args[0]}): $(jq -r '.message // empty' "$lab/.reply" 2>/dev/null)"
		fi
		if [ "${args[0]}" = create-project ]; then
			store=$(jq -r '.project.path' "$lab/.reply") || die "create-project answered no project path"
		fi
		k=$((k + 1))
	done
	[ -n "$store" ] || die "checkpoint $id: the recipe creates no project"
	read -r pw ph yaw pitch projection zoom pan background grids <<< "$(jq -r '
		.native.pose | [(.width // 640), (.height // 480), (.yaw // 0), (.pitch // 0),
		(.projection // "ortho"), (.zoom // 0), (.pan // "0,0"), (.background // "light"),
		(.grids // false)] | @tsv' <<< "$cp")" || die "checkpoint $id: unusable pose"
	png=$lab/$id.png
	start=$(now_s)
	BEAMCRAFT_CONFIG_DIR=$cfg "$ui" --store "$store" --screenshot "$png" --width "$pw" \
		--height "$ph" --yaw "$yaw" --pitch "$pitch" --projection "$projection" \
		--zoom "$zoom" --pan "$pan" --background "$background" --grids "$grids" \
		--samples 1 >"$lab/$id.json" ||
		die "beamcraft-ui could not render checkpoint $id: $(cat "$lab/$id.json")"
	end=$(now_s)
	elapsed=$(awk -v a="$start" -v b="$end" 'BEGIN { printf "%.3f", b - a }')
	lit=$(jq '.lit_pixels' "$lab/$id.json") || die "the screenshot reply of $id names no lit_pixels"
	window_json=null
	if [ "$window" = 1 ]; then
		BEAMCRAFT_CONFIG_DIR=$cfg "$ui" --store "$store" --config-dir "$cfg" \
			--window-shot "$lab/$id.window.png" >"$lab/$id.window.txt" 2>&1 ||
			die "beamcraft-ui could not take the window picture of checkpoint $id"
		window_json=$(jq -cn --arg png "run-$run/$id.window.png" '$png')
	fi
	jq -cn --argjson run "$run" --arg id "$id" --arg png "run-$run/$id.png" \
		--arg sha "$(sha256 "$png")" --argjson lit "$lit" --argjson seconds "$elapsed" \
		--argjson window "$window_json" '{run: $run, id: $id, png: $png, sha256: $sha,
			lit_pixels: $lit, seconds: $seconds, window: $window}' >>"$rows"
}

compare() {
	need ffmpeg
	need ffprobe
	need shasum
	[ -n "$clip" ] && [ -n "$out" ] || usage
	[ ! -e "$out/report.json" ] || die "a report already exists in $out"
	mkdir -p "$out/reference" "$out/side-by-side" "$out/overlay"
	reference=$(jq -c '.reference' "$manifest")
	want_sha=$(jq -r '.sha256' <<< "$reference")
	read -r want_w want_h want_fps <<< "$(jq -r '[.size[0], .size[1], .fps] | @tsv' <<< "$reference")"
	count=$(jq '.checkpoints | length' "$manifest")
	[ "$count" -ge 1 ] || die "the manifest declares no checkpoint"
	ledger=
	if [ -n "$native" ]; then
		[ -f "$native/ledger.json" ] || die "no ledger.json under $native: record first"
		[ "$(jq -r '.manifest' "$native/ledger.json")" = "$title" ] ||
			die "the ledger under $native belongs to another manifest"
		ledger=$native/ledger.json
	fi

	# The reference: present, the authorized original, and the file the manifest describes.
	reference_note=
	if [ ! -f "$clip" ]; then
		reference_note="the authorized original is not at $clip. Obtain it through the owner-authorized GET: this harness downloads nothing and gets around no refusal (the attachment host answers HEAD with 403 by design)"
	elif [ "$(sha256 "$clip")" != "$want_sha" ]; then
		reference_note="the file at $clip is not the authorized original: its SHA-256 differs from the manifest"
	else
		probe=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height,r_frame_rate \
			-of csv=p=0 "$clip") || die "ffprobe could not read $clip"
		got_fps=$(printf '%s\n' "$probe" | awk -F, '{ split($3, r, "/"); printf "%g", r[1] / r[2] }')
		got_size=$(printf '%s\n' "$probe" | awk -F, '{ print $1 "x" $2 }')
		[ "$got_size" = "${want_w}x${want_h}" ] && [ "$got_fps" = "$want_fps" ] ||
			reference_note="the clip is ${got_size} at ${got_fps} fps; the manifest declares ${want_w}x${want_h} at ${want_fps} fps"
	fi

	rows=$out/.rows.jsonl
	: > "$rows"
	ci=0
	while [ "$ci" -lt "$count" ]; do
		cp=$(jq -c --argjson i "$ci" '.checkpoints[$i]' "$manifest")
		id=$(jq -r '.id' <<< "$cp")
		frame=$(jq -r '.frame' <<< "$cp")
		caption=$(jq -r '.caption // ""' <<< "$cp")
		STATUS=hold
		REASON=$reference_note
		REST='{}'
		if [ -z "$reference_note" ]; then
			check_checkpoint "$frame" "$out/reference/$id.png"
		fi
		jq -cn --arg id "$id" --argjson frame "$frame" --arg caption "$caption" \
			--arg status "$STATUS" --arg reason "$REASON" --argjson rest "$REST" \
			'{id: $id, frame: $frame, caption: $caption, status: $status,
				reason: (if $reason == "" then null else $reason end)} + $rest' >>"$rows"
		ci=$((ci + 1))
	done

	# The runs: at least three, and the same picture in every one of them.
	runs_status=absent
	runs_note="no native recording supplied"
	if [ -n "$ledger" ]; then
		check_runs
	fi
	case $runs_status in
	identical) runs_ok=true ;;
	*) runs_ok=false ;;
	esac

	passes=$(jq -s '[.[] | select(.status == "pass")] | length' "$rows")
	fails=$(jq -s '[.[] | select(.status == "fail")] | length' "$rows")
	holds=$(jq -s '[.[] | select(.status == "hold")] | length' "$rows")
	if [ "$fails" -gt 0 ] || [ "$runs_status" = differ ]; then
		verdict=fail
		code=$EXIT_DIFF
	elif [ "$holds" = 0 ] && [ "$passes" = "$count" ] && [ "$runs_ok" = true ]; then
		verdict=pass
		code=0
	else
		verdict=hold
		code=$EXIT_HOLD
	fi
	jq -n --arg manifest "$title" --arg sha "$want_sha" --arg note "$reference_note" \
		--arg runs_status "$runs_status" --arg runs_note "$runs_note" \
		--argjson runs_detail "${RUNS_DETAIL:-[]}" --slurpfile cps "$rows" --arg verdict "$verdict" \
		--argjson segments "$(jq -c '.segments // []' "$manifest")" '
		{schema: 1, manifest: $manifest, viewport_verdict: $verdict,
		parity: "not issued by this tool. It still needs the task outcomes, the controls, the action counts, three native runs by a person under the same conditions, cancel, error and reopen, and the owner looking at the pictures.",
		reference: {sha256: $sha, status: (if $note == "" then "verified" else "hold" end),
			note: (if $note == "" then "the authorized original, digest and format as declared" else $note end)},
		runs: {status: $runs_status, note: $runs_note, differences: $runs_detail},
		segments: $segments, checkpoints: $cps}' >"$out/report.json"
	rm "$rows"
	jq -r 'def aspect: . * 100 | round / 100;
		def side: if . then "\(.w)×\(.h), aspect \(.aspect | aspect), \(.keyed) px" else "—" end;
		"", "# Viewport comparison: \(.manifest)", "",
		"- Reference: **\(.reference.status)** — \(.reference.note)",
		"- Runs: **\(.runs.status)** — \(.runs.note)",
		"- Clock: machine. The ledger seconds are one scripted render each; the clip shows a person. They are not compared.",
		"- Parity: \(.parity)", "",
		"| Checkpoint | Frame | Caption | Reference | Native run 1 | Δ aspect | Δ centre px, scale | Status |",
		"|---|---|---|---|---|---|---|---|",
		(.checkpoints[] | "| \(.id) | \(.frame) | \(.caption) | \(.reference | side) | \(if .native then .native[0] | side else "—" end) | \(if .aspect_difference == null then "—" else "\(.aspect_difference * 1000 | round / 10)%" end) | \(if .alignment == null then "—" else "\(.alignment.dcx), \(.alignment.dcy), \(.alignment.scale | aspect)" end) | **\(.status)**\(if .reason then " — \(.reason)" else "" end) |"),
		"", "Viewport verdict: **\(.viewport_verdict)**", "",
		(.segments | if length > 0 then ["## Segments declared in the manifest (observed by the reviewer, not measured)", "",
			"| Caption | From frame | To frame |", "|---|---|---|"] + map("| \(.caption) | \(.from) | \(.to) |") + [""] else [] end | .[])' \
		"$out/report.json" >"$out/report.md"
	cat "$out/report.md"
	exit "$code"
}

# check_checkpoint <frame> <crop>: sets STATUS, REASON and REST. Reads `cp`, `id`, `clip`,
# `ledger`, `native` and `out`.
check_checkpoint() {
	local frame=$1 crop=$2 viewport measure_json key roi ref_json tolerance
	local hold recipe native_json runs r rel file picture native_rows png off in_tol
	local align align_limits aligned vx vy vw vh
	REASON=
	viewport=$(jq -r '(.viewport // empty) | @tsv' <<< "$cp")
	if [ -z "$viewport" ]; then
		REASON="no viewport declared"
		return
	fi
	read -r vx vy vw vh <<< "$viewport"
	if ! ffmpeg -v error -y -i "$clip" -vf "select='eq(n,$frame)',format=rgb24,crop=$vw:$vh:$vx:$vy" \
		-frames:v 1 -update 1 "$crop" 2>"$out/.ffmpeg"; then
		REASON="ffmpeg could not cut frame $frame: $(head -c 200 "$out/.ffmpeg")"
		return
	fi
	if [ ! -s "$crop" ]; then
		REASON="frame $frame is not in the clip"
		return
	fi
	measure_json=$(jq -c '.measure // empty' <<< "$cp")
	if [ -z "$measure_json" ]; then
		hold=$(jq -r '.native.hold // empty' <<< "$cp")
		if [ -n "$hold" ]; then
			REASON="native: $hold"
		else
			REASON="no measure declared"
		fi
		return
	fi
	key=$(jq -c '.key' <<< "$measure_json")
	roi=$(jq -rc '.roi // empty' <<< "$measure_json")
	if ! measure "$crop" "$key" "$roi"; then
		REASON="the key matches nothing in frame $frame"
		return
	fi
	if [ "$M_EDGE" = 1 ]; then
		REASON="the keyed silhouette of frame $frame reaches the border of the measured area; widen the viewport or move the roi"
		return
	fi
	ref_json=$(jq -cn --argjson w "$M_W" --argjson h "$M_H" --argjson cx "$M_CX" --argjson cy "$M_CY" \
		--argjson n "$M_N" '{w: $w, h: $h, cx: $cx, cy: $cy, keyed: $n, aspect: ($h / $w)}')
	tolerance=$(jq -r '.tolerance // 0.05' <<< "$measure_json")
	REST=$(jq -cn --argjson ref "$ref_json" '{reference: $ref}')

	# The native side: a ledger, then a recipe that was recorded, then the frames themselves.
	hold=$(jq -r '.native.hold // empty' <<< "$cp")
	recipe=$(jq -c '.native.recipe // empty' <<< "$cp")
	hold=$(jq -r '.native.hold // empty' <<< "$cp")
	if [ -n "$hold" ]; then
		REASON="native: $hold"
		return
	fi
	if [ -z "$ledger" ]; then
		REASON="no native recording supplied (--native DIR)"
		return
	fi
	if [ -n "$hold" ]; then
		REASON="native: $hold"
		return
	fi
	if [ -z "$recipe" ]; then
		REASON="the manifest declares no native recipe"
		return
	fi
	native_json=$(jq -c '.native' <<< "$cp")
	key=$(jq -c '.key' <<< "$native_json")
	roi=$(jq -rc '.roi // empty' <<< "$native_json")
	runs=$(jq '.runs | length' "$ledger")
	if [ "$runs" -lt "$RUNS_REQUIRED" ]; then
		REASON="the ledger holds $runs runs; $RUNS_REQUIRED are required"
		return
	fi
	native_rows='[]'
	png=
	r=0
	while [ "$r" -lt "$runs" ]; do
		rel=$(jq -r --arg id "$id" --argjson r "$r" '.runs[$r].checkpoints[] | select(.id == $id) | .png' "$ledger")
		if [ -z "$rel" ]; then
			REASON="run $((r + 1)) holds no frame of this checkpoint"
			return
		fi
		file=$native/$rel
		if [ ! -s "$file" ]; then
			REASON="the frame of run $((r + 1)) is missing: $rel"
			return
		fi
		if ! measure "$file" "$key" "$roi"; then
			REASON="the native key matches nothing in run $((r + 1))"
			return
		fi
		if [ "$M_EDGE" = 1 ]; then
			REASON="the keyed native silhouette of run $((r + 1)) reaches the border of the measured area"
			return
		fi
		picture=$(size_of "$file") || die "unreadable picture: $file"
		if [ "$picture" != "${vw}x${vh}" ]; then
			REASON="the native frame is $picture; the viewport is ${vw}x${vh}"
			return
		fi
		[ "$r" != 0 ] || png=$file
		native_rows=$(jq -cn --argjson rows "$native_rows" --argjson run "$((r + 1))" --argjson w "$M_W" \
			--argjson h "$M_H" --argjson cx "$M_CX" --argjson cy "$M_CY" --argjson n "$M_N" \
			'$rows + [{run: $run, w: $w, h: $h, cx: $cx, cy: $cy, keyed: $n, aspect: ($h / $w)}]')
		r=$((r + 1))
	done
	off=$(jq -n --argjson ref "$ref_json" --argjson rows "$native_rows" \
		'[$rows[] | .aspect / $ref.aspect - 1 | if . < 0 then -. else . end] | max')
	align=$(jq -n --argjson ref "$ref_json" --argjson rows "$native_rows" \
		'{dcx: $rows[0].cx - $ref.cx, dcy: $rows[0].cy - $ref.cy, scale: $rows[0].h / $ref.h}')
	aligned=true
	align_limits=$(jq -c '.align // empty' <<< "$native_json")
	if [ -n "$align_limits" ]; then
		aligned=$(jq -n --argjson a "$align" --argjson l "$align_limits" \
			'(($a.dcx | length) <= $l.centroid_px) and (($a.dcy | length) <= $l.centroid_px) and ((($a.scale - 1) | length) <= $l.scale)')
	fi
	in_tol=$(jq -n --argjson off "$off" --argjson tol "$tolerance" '$off <= $tol')
	STATUS=fail
	if [ "$in_tol" = true ] && [ "$aligned" = true ]; then
		STATUS=pass
	elif [ "$in_tol" = false ]; then
		REASON="the native silhouette's aspect differs from the reference's by more than the tolerated $(jq -n --argjson t "$tolerance" '$t * 100')%"
	else
		REASON="the native silhouette is off the reference's centre or scale by more than the declared align limits"
	fi
	REST=$(jq -n --argjson rest "$REST" --argjson rows "$native_rows" --argjson off "$off" --argjson align "$align" \
		'$rest + {native: $rows, aspect_difference: $off, alignment: $align}')
	composite "$crop" "$png" "$id"
}

# check_runs: sets runs_status, runs_note and RUNS_DETAIL from the ledger. Reads `native`.
check_runs() {
	local ledger_runs ids id shas first other pixels
	RUNS_DETAIL='[]'
	ledger_runs=$(jq '.runs | length' "$ledger")
	runs_status=incomplete
	if [ "$ledger_runs" -lt "$RUNS_REQUIRED" ]; then
		runs_note="the ledger holds $ledger_runs runs; $RUNS_REQUIRED are required"
		return
	fi
	ids=$(jq -r '.runs[0].checkpoints[].id' "$ledger")
	if [ -z "$ids" ]; then
		runs_status=empty
		runs_note="the ledger holds no frame: no checkpoint declares a recipe"
		return
	fi
	# The frames as they are on disk now, not the digests the ledger wrote down.
	shas=1
	for id in $ids; do
		for rel in $(jq -r --arg id "$id" '.runs[].checkpoints[] | select(.id == $id) | .png' "$ledger"); do
			if [ ! -s "$native/$rel" ]; then
				runs_status=hold
				runs_note="the frame $rel of checkpoint $id is missing"
				return
			fi
		done
		shas=$(jq -r --arg id "$id" '.runs[].checkpoints[] | select(.id == $id) | .png' "$ledger" |
			while IFS= read -r rel; do sha256 "$native/$rel"; done | sort -u | wc -l | tr -d ' ')
		[ "$shas" = 1 ] || break
	done
	if [ "$shas" != 1 ]; then
		# Name the first other run whose picture differs from run 1, and by how many pixels.
		first=$(jq -r --arg id "$id" '.runs[0].checkpoints[] | select(.id == $id) | .png' "$ledger")
		other_run=2
		pixels=0
		while [ "$other_run" -le "$ledger_runs" ] && [ "$pixels" = 0 ]; do
			other=$(jq -r --arg id "$id" --argjson r "$((other_run - 1))" \
				'.runs[$r].checkpoints[] | select(.id == $id) | .png' "$ledger")
			pixels=$(differing_pixels "$native/$first" "$native/$other") ||
				die "ffmpeg could not compare the runs of checkpoint $id"
			other_run=$((other_run + 1))
		done
		other_run=$((other_run - 1))
		RUNS_DETAIL=$(jq -cn --arg id "$id" --argjson run "$other_run" --argjson pixels "$pixels" \
			'[{id: $id, other_run: $run, differing_pixels: $pixels}]')
		runs_note="runs differ: checkpoint $id, $pixels pixels differ between run 1 and run $other_run"
		return
	fi
	runs_status=identical
	runs_note="$ledger_runs runs, every recorded frame byte-identical in all of them"
}

case $mode in
record) record ;;
compare) compare ;;
*) usage ;;
esac
