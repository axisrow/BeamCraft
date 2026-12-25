#!/usr/bin/env bash
# Tests for the ATTRIBUTION.md merge rule (issue #737, measure A2). Every pull
# request that ships an asset appends one row to the first table, at one place,
# so two open pull requests met in a conflict at the first refresh. The union
# driver named in .gitattributes keeps both sides' rows instead. It also keeps
# two divergent edits of one row, where a text merge stops for a person, so the
# first check refuses a doubled row in the committed file; the others pin what
# the driver does, in a synthetic repository. The driver is read from the
# checked-out .gitattributes: a branch cut before the rule merges the file the
# old way once, at its first merge of master.

set -u

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FILE=ATTRIBUTION.md
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
FAILED=0

# assert_eq <want> <got> <label>
assert_eq() {
	[ "$1" = "$2" ] || {
		echo "FAIL $3: got '$2', want '$1'"
		FAILED=1
	}
}

# row_keys <file>: the key of every table row in file order. A row is keyed by
# its first backticked path, the lead asset: a slice that ships a new library
# appends a path to the first cell of its environment's row, so the whole cell
# is no key. A row without a backticked path keeps its whole first cell.
# Separator rows carry no asset.
row_keys() {
	awk -F'|' '/^\|/ {
		cell = $2
		gsub(/^[ \t]+|[ \t]+$/, "", cell)
		if (cell ~ /^-+$/) next
		key = cell
		if (match(cell, /`[^`]+`/)) key = substr(cell, RSTART + 1, RLENGTH - 2)
		print key
	}' "$1"
}

# doubled_keys <file>: the key of every row that occurs more than once, the
# asset that two rows name.
doubled_keys() {
	row_keys "$1" | LC_ALL=C sort | LC_ALL=C uniq -d
}

# keys: the assets of the synthetic file's rows that start with one, sorted and
# joined: +A+B+ifc+one.
keys() {
	awk -F'|' '/^\| `/ {
		cell = $2
		gsub(/^[ \t`]+|[ \t]+$/, "", cell)
		sub(/`.*/, "", cell)
		print cell
	}' "$R/$FILE" | LC_ALL=C sort | sed 's/^/+/' | tr -d '\n'
}

## 1. The committed tree: the rule is bound and no row is doubled.
assert_eq "$FILE: merge: union" "$(git -C "$ROOT" check-attr merge -- "$FILE")" \
	"the union driver is bound to $FILE"
assert_eq "" "$(doubled_keys "$ROOT/$FILE")" "every row of $FILE names one asset"

## 2. A synthetic repository with a file of the same shape: a first table that
## pull requests append to, a blank line, a second table.
R=$TMP/repo
git init -q -b master "$R"
git -C "$R" config user.name "attribution merge test"
git -C "$R" config user.email attribution-merge-test@example.invalid
printf '* -text\n' >"$R/.gitattributes"
{
	echo '| Asset | Author | Source | SPDX licence | Use |'
	echo '|-------|--------|--------|--------------|-----|'
	echo '| `one` | Author | Source | `MPL-2.0` | Use |'
	echo '| Test data: `fixtures/**` and the fixtures the tests generate | Author | Source | `MPL-2.0` | Use |'
	echo
	echo '| Package and version | Use |'
	echo '|---------------------|-----|'
	echo '| `ifc` | IFC/STEP parsing |'
} >"$R/$FILE"
git -C "$R" add -A
git -C "$R" commit -qm "a file shaped like $FILE"

# add_row <asset>: appends a row where an asset pull request adds it, after the
# last row of the first table.
add_row() {
	awk -v row="| \`$1\` | Author | Source | \`MPL-2.0\` | Use |" \
		'!added && /^$/ { print row; added = 1 } { print }' "$R/$FILE" >"$R/$FILE.new"
	mv "$R/$FILE.new" "$R/$FILE"
}

# edit_use <asset> <use>: changes the Use cell of the asset's row.
edit_use() {
	awk -v asset="$1" -v use="$2" \
		'index($0, "`" asset "`") { sub(/\| Use \|$/, "| " use " |") } { print }' "$R/$FILE" >"$R/$FILE.new"
	mv "$R/$FILE.new" "$R/$FILE"
}

# add_path <asset> <path>: appends a path to the first cell of the asset's row,
# as a slice that ships a new library in an environment does.
add_path() {
	awk -v asset="$1" -v path="$2" '
		index($0, "`" asset "`") {
			at = index($0, "`" asset "`") + length(asset) + 1
			print substr($0, 1, at) ", `" path "`" substr($0, at + 1)
			next
		}
		{ print }' "$R/$FILE" >"$R/$FILE.new"
	mv "$R/$FILE.new" "$R/$FILE"
}

# side <branch> <asset>: a branch of master that appends one asset row.
side() {
	git -C "$R" checkout -q -b "$1" master
	add_row "$2"
	git -C "$R" commit -qam "append $2"
}

# merge <ours> <theirs>: the exit code of git merge, then either the assets of
# the merged file or, after a conflict, the unmerged paths.
merge() {
	local code
	git -C "$R" checkout -q "$1"
	git -C "$R" merge -q --no-edit "$2" >/dev/null 2>&1
	code=$?
	if [ "$code" -eq 0 ]; then
		printf '%s:%s' "$code" "$(keys)"
	else
		printf '%s:%s' "$code" "$(git -C "$R" diff --name-only --diff-filter=U | tr '\n' ' ')"
	fi
}

## 3. Without the rule, two rows appended at one place conflict: the cost the
## rule removes.
side ours A
side theirs B
assert_eq "1:$FILE " "$(merge ours theirs)" \
	"without the rule two rows appended at one place conflict"
git -C "$R" merge --abort

## 4. With the rule the same merge keeps both rows, each once.
echo "$FILE merge=union" >>"$R/.gitattributes"
git -C "$R" checkout -q master
git -C "$R" commit -qam "bind the union driver"
side ours-with-rule A
side theirs-with-rule B
assert_eq "0:+A+B+ifc+one" "$(merge ours-with-rule theirs-with-rule)" \
	"with the rule the merge is clean and keeps both rows"
assert_eq "" "$(doubled_keys "$R/$FILE")" "the merged file names each asset once"

## 5. The blind spot of the rule: one row edited on both sides merges without a
## word and keeps both versions, also when one side appended a path to the
## first cell; the row check names the asset either way.
git -C "$R" checkout -q -b edit-ours master
edit_use one "the use ours describes"
add_path one one-extra.lib
git -C "$R" commit -qam "edit a row"
git -C "$R" checkout -q -b edit-theirs master
edit_use one "the use theirs describes"
git -C "$R" commit -qam "edit a row"
assert_eq "0:+ifc+one+one" "$(merge edit-ours edit-theirs)" \
	"two edits of one row merge without a conflict marker"
assert_eq "one" "$(doubled_keys "$R/$FILE")" "the row check names the doubled asset"

## 6. The same for a row that does not start with a path: two slices that each
## add a fixture directory leave two rows; the row check names the asset.
git -C "$R" checkout -q -b data-ours master
add_path 'fixtures/**' 'more-ours/**'
git -C "$R" commit -qam "add a fixture directory"
git -C "$R" checkout -q -b data-theirs master
add_path 'fixtures/**' 'more-theirs/**'
git -C "$R" commit -qam "add a fixture directory"
assert_eq "0:+ifc+one" "$(merge data-ours data-theirs)" \
	"two edits of a row without a leading path merge without a conflict marker"
assert_eq "fixtures/**" "$(doubled_keys "$R/$FILE")" \
	"the row check names the asset of a row that does not start with one"

if [ "$FAILED" -ne 0 ]; then
	echo 'attribution-merge tests failed.'
	exit 1
fi
echo 'attribution-merge tests passed.'
