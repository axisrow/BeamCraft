#!/usr/bin/env bash
# Tests for tools/pr-overlap.sh: a fake `gh` serves the open pull requests as
# fixtures, after the test-ci-queue-alert.sh precedent, so the real script's
# pathspec matching, output and exit codes run without any external query.

set -u

ROOT=$(cd "$(dirname "$0")" && pwd)
OVERLAP=$ROOT/pr-overlap.sh
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
FAILED=0
BIN=$TMP/bin
FIX=$TMP/fixtures
mkdir -p "$BIN" "$FIX"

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

# The fake gh answers only the one query the script makes and serves the
# fixture named by FIXTURE; without a fixture it fails, as gh does without
# credentials.
cat >"$BIN/gh" <<'SHIM'
#!/usr/bin/env bash
case " $* " in
*" pr list "*" --state open "*" --json number,headRefName,files "*) ;;
*) echo "gh: unexpected query: $*" >&2; exit 1 ;;
esac
if [ -n "${FIXTURE:-}" ] && [ -f "$FIXTURE" ]; then
	cat "$FIXTURE"
else
	echo "gh: no credentials or no fixture" >&2
	exit 1
fi
SHIM
chmod +x "$BIN/gh"

# run <fixture> <pathspec>...: the script with the fake gh; output in $OUT,
# exit code in $CODE.
run() {
	local fixture=$1
	shift
	OUT=$(PATH="$BIN:$PATH" FIXTURE="$FIX/$fixture" bash "$OVERLAP" "$@" 2>&1)
	CODE=$?
}

# pr <number> <branch> <path>...: one open pull request as gh lists it.
pr() {
	local number=$1 branch=$2
	shift 2
	jq -n --argjson number "$number" --arg branch "$branch" --args \
		'{number: $number, headRefName: $branch, files: [$ARGS.positional[] | {path: .}]}' "$@"
}

{
	echo '['
	pr 11 feat/array crates/commands/src/array.rs docs/design/t03-transform-ops.md
	echo ','
	pr 12 chore/tools tools/fork-sync.sh tools/test-fork-sync.sh
	echo ']'
} >"$FIX/two.json"
printf '[]' >"$FIX/none.json"
printf '[{"number": 1}]' >"$FIX/malformed.json"

## 1. No pathspec: the usage and exit 2, and gh is not asked.
run two.json
assert_eq "$CODE" "2" "no pathspec exit code"
assert_contains "$OUT" "usage: bash tools/pr-overlap.sh" "no pathspec prints the usage"
assert_lacks "$OUT" "gh:" "no pathspec asks nothing"

## 2. An exact file names its pull request and nothing else; an overlap exits 1.
run two.json crates/commands/src/array.rs
assert_eq "$CODE" "1" "exact file overlap exit code"
assert_contains "$OUT" "#11 feat/array: crates/commands/src/array.rs" \
	"exact file names the pull request and the file"
assert_contains "$OUT" "overlapping: 1 of 2 open pull requests" "exact file summary"
assert_lacks "$OUT" "#12" "exact file leaves the other pull request out"

## 3. A directory covers everything below it, with and without a trailing slash.
run two.json crates/commands docs/
assert_eq "$CODE" "1" "directory overlap exit code"
assert_contains "$OUT" "#11 feat/array: docs/design/t03-transform-ops.md" \
	"directory prefix matches a file below it"
assert_lacks "$OUT" "#12" "directory leaves an unrelated pull request out"

## 4. A shell glob matches by pattern.
run two.json 'tools/*.sh'
assert_eq "$CODE" "1" "glob overlap exit code"
assert_contains "$OUT" "#12 chore/tools: tools/test-fork-sync.sh" "glob matches a file"
assert_lacks "$OUT" "#11" "glob leaves the other pull request out"

## 5. No open pull request writes there: exit 0, nothing named.
run two.json docs/architecture.md .gitattributes
assert_eq "$CODE" "0" "no overlap exit code"
assert_contains "$OUT" "no open pull request writes in the requested paths (2 open)" \
	"no overlap message"
assert_lacks "$OUT" "#" "no overlap names no pull request"

## 6. gh fails: exit 2, which is not an overlap.
run missing.json .gitattributes
assert_eq "$CODE" "2" "failing gh exit code"
assert_contains "$OUT" "cannot list the open pull requests" "failing gh names the cause"

## 7. A malformed list fails loudly instead of reading as no overlap.
run malformed.json .gitattributes
assert_eq "$CODE" "2" "malformed list exit code"
assert_contains "$OUT" "cannot read the pull request list" "malformed list names the cause"

## 8. An empty list of pull requests is no overlap.
run none.json crates
assert_eq "$CODE" "0" "empty pull request list exit code"
assert_contains "$OUT" "(0 open)" "empty list reports zero open pull requests"

if [ "$FAILED" -ne 0 ]; then
	echo 'pr-overlap tests failed.'
	exit 1
fi
echo 'pr-overlap tests passed.'
