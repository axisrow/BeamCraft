#!/usr/bin/env bash
# Tests for tools/fork-sync.sh and tools/upstream-mirror.sh: synthetic
# repositories with bare origin and upstream remotes plus fake `cargo` and
# `gh` let the real scripts run end to end without any external writes.
# Guards the conflict policy directly: fork-only conflicts keep the fork
# version (sync) or resolve to the upstream side (mirror) and the sync
# proceeds, while any shared-path conflict must abort the merge and push
# nothing — the old auto-keep-all form silently deleted upstream-added paths
# (the 2026-11 steel crate) instead. Also guards the stripe list itself
# (tools/fork-stripes.txt): the delta mode separates content from stripes,
# and a malformed list dies loudly instead of stripping by accident.

set -u

ROOT=$(cd "$(dirname "$0")" && pwd)
SYNC=$ROOT/fork-sync.sh
MIRROR=$ROOT/upstream-mirror.sh
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
FAILED=0

note() {
	echo "$@"
}

assert_rc() {
	# assert_rc <want> <got> <label>
	if [ "$1" != "$2" ]; then
		echo "FAIL $3: exit $2, want $1"
		FAILED=1
	fi
}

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

assert_file_equals() {
	# assert_file_equals <path> <want> <label>
	local got
	got=$(cat "$1" 2>/dev/null || echo "<missing>")
	if [ "$got" != "$2" ]; then
		echo "FAIL $3: got '$got', want '$2'"
		FAILED=1
	fi
}

# The fake cargo: the gate calls exit 0, sync-trailer prints a receipt line,
# verify-sync accepts it. The script under test only checks exit codes and
# captures the trailer, so the shapes stay minimal.
make_fake_cargo() {
	mkdir -p "$TMP/bin"
	cat >"$TMP/bin/cargo" <<'SHIM'
#!/usr/bin/env bash
case " $* " in
*" sync-trailer "*) echo "Tested-sync-tree: stub-receipt-for-harness"; exit 0 ;;
esac
exit 0
SHIM
	chmod +x "$TMP/bin/cargo"
}

# The stripe list the synthetic repos carry: one file stripe, one directory
# stripe, a doomed path (deleted fork-side), the tools path the mirror replay
# test uses, and the list file itself, which is its own stripe.
STRIPE_LIST='docs/fork-only.md
fork-assets
doomed.txt
tools/fork-only-tool.sh
tools/fork-stripes.txt'

git_init_config() {
	git -C "$1" init -q -b master
	git -C "$1" config user.email fork-sync-test@example.invalid
	git -C "$1" config user.name "fork sync test"
}

write_stripes() {
	# write_stripes <repo-dir> <extra-first-line-or-empty>
	mkdir -p "$1/tools"
	{
		[ -n "$2" ] && printf '%s\n' "$2"
		printf '%s\n' "$STRIPE_LIST"
	} >"$1/tools/fork-stripes.txt"
}

# make_repo <scenario-root> <with-shared>: builds <root>/repo on top of a base
# commit, an upstream side with a conflicting fork-only edit (file and
# directory stripes), a divergent clean path and an edit to doomed.txt
# (deleted fork-side), and a fork side that also carries the stripe list —
# upstream never does, so the list file itself shows up as fork-only in the
# delta. with-shared=yes additionally conflicts shared.txt on both sides.
make_repo() {
	local root=$1 with_shared=$2 dir
	dir=$root/repo
	mkdir -p "$dir/tools" "$dir/docs" "$dir/fork-assets"
	git_init_config "$dir"
	printf 'fork-only base\n' >"$dir/docs/fork-only.md"
	printf 'asset base\n' >"$dir/fork-assets/base.dat"
	printf 'shared base\n' >"$dir/shared.txt"
	printf 'clean base\n' >"$dir/clean.txt"
	printf 'doomed base\n' >"$dir/doomed.txt"
	git -C "$dir" add -A
	git -C "$dir" commit -qm base

	git -C "$dir" clone -q --bare . "$root/origin.git"
	git -C "$dir" clone -q --bare . "$root/upstream.git"
	git -C "$dir" remote add origin "$root/origin.git"
	git -C "$dir" remote add upstream "$root/upstream.git"
	git -C "$dir" push -q origin master

	git -C "$dir" checkout -qb upstream-side
	printf 'fork-only upstream\n' >"$dir/docs/fork-only.md"
	printf 'asset upstream\n' >"$dir/fork-assets/base.dat"
	printf 'clean base\nclean upstream line\n' >"$dir/clean.txt"
	printf 'doomed upstream edit\n' >"$dir/doomed.txt"
	if [ "$with_shared" = yes ]; then
		printf 'shared upstream\n' >"$dir/shared.txt"
	fi
	git -C "$dir" add -A
	git -C "$dir" commit -qm upstream-work
	git -C "$dir" push -q upstream upstream-side:master
	git -C "$dir" checkout -q master

	# The fork side: its own stripes edits plus the stripe list itself, which
	# upstream never carries.
	write_stripes "$dir" ""
	printf 'fork-only fork\n' >"$dir/docs/fork-only.md"
	printf 'asset fork\n' >"$dir/fork-assets/base.dat"
	if [ "$with_shared" = yes ]; then
		printf 'shared fork\n' >"$dir/shared.txt"
	fi
	git -C "$dir" rm -q doomed.txt
	git -C "$dir" add -A
	git -C "$dir" commit -qm fork-work
	git -C "$dir" push -q origin master
}

# make_pr_repo <scenario-root>: a fork repo whose master carries a merged PR
# of two commits — one fork-only, one mixed — as a merge commit with two
# parents, over an upstream side that diverged after the base. Prints
# "<merge-oid> <upstream-sha>".
make_pr_repo() {
	local root=$1 dir
	dir=$root/repo
	mkdir -p "$dir/tools" "$dir/docs"
	git_init_config "$dir"
	printf 'shared base\n' >"$dir/shared.txt"
	printf 'clean base\n' >"$dir/clean.txt"
	git -C "$dir" add -A
	git -C "$dir" commit -qm base
	git -C "$dir" clone -q --bare . "$root/origin.git"
	git -C "$dir" clone -q --bare . "$root/upstream.git"
	git -C "$dir" remote add origin "$root/origin.git"
	git -C "$dir" remote add upstream "$root/upstream.git"
	git -C "$dir" push -q origin master

	git -C "$dir" checkout -qb upstream-side
	printf 'clean base\nclean upstream line\n' >"$dir/clean.txt"
	git -C "$dir" add -A
	git -C "$dir" commit -qm upstream-work
	git -C "$dir" push -q upstream upstream-side:master

	git -C "$dir" checkout -q master
	git -C "$dir" checkout -qb pr-branch
	# A commit made only of stripe paths; it brings the stripe list itself,
	# which upstream never carries.
	write_stripes "$dir" ""
	printf 'fork-only fork\n' >"$dir/docs/fork-only.md"
	git -C "$dir" add -A
	git -C "$dir" commit -qm fork-only-commit
	# A mixed commit: one shared path, one stripe path.
	printf 'shared base\nshared fork line\n' >"$dir/shared.txt"
	mkdir -p "$dir/tools"
	printf 'tool\n' >"$dir/tools/fork-only-tool.sh"
	git -C "$dir" add -A
	git -C "$dir" commit -qm mixed-commit
	git -C "$dir" checkout -q master
	git -C "$dir" merge -q --no-ff pr-branch -m "Merge pull request #42 from fork/pr-branch"
	git -C "$dir" push -q origin master
	printf '%s %s\n' "$(git -C "$dir" rev-parse master)" "$(git -C "$dir" rev-parse upstream-side)"
}

# make_pr_conflict_repo <scenario-root>: like make_pr_repo, but the PR's last
# commit is a mixed commit whose stripe path is modified after it was created,
# so replaying it onto upstream/master conflicts on a modify/delete of a
# stripe path while its shared hunks apply cleanly. Prints
# "<merge-oid> <upstream-sha>".
make_pr_conflict_repo() {
	local root=$1 dir
	dir=$root/repo
	mkdir -p "$dir/tools" "$dir/docs"
	git_init_config "$dir"
	printf 'shared base\n' >"$dir/shared.txt"
	printf 'clean base\n' >"$dir/clean.txt"
	git -C "$dir" add -A
	git -C "$dir" commit -qm base
	git -C "$dir" clone -q --bare . "$root/origin.git"
	git -C "$dir" clone -q --bare . "$root/upstream.git"
	git -C "$dir" remote add origin "$root/origin.git"
	git -C "$dir" remote add upstream "$root/upstream.git"
	git -C "$dir" push -q origin master

	git -C "$dir" checkout -qb upstream-side
	printf 'clean base\nclean upstream line\n' >"$dir/clean.txt"
	git -C "$dir" add -A
	git -C "$dir" commit -qm upstream-work
	git -C "$dir" push -q upstream upstream-side:master

	git -C "$dir" checkout -q master
	git -C "$dir" checkout -qb pr-branch
	# A commit made only of stripe paths; it brings the stripe list itself.
	write_stripes "$dir" ""
	printf 'fork-only fork\n' >"$dir/docs/fork-only.md"
	git -C "$dir" add -A
	git -C "$dir" commit -qm fork-only-commit
	# A mixed commit: one shared path, one stripe path.
	printf 'shared base\nshared fork line\n' >"$dir/shared.txt"
	mkdir -p "$dir/tools"
	printf 'tool\n' >"$dir/tools/fork-only-tool.sh"
	git -C "$dir" add -A
	git -C "$dir" commit -qm mixed-commit
	# A mixed commit whose stripe path conflicts on the replay: fork-only.md
	# is modified here and exists nowhere on the upstream side.
	printf 'shared base\nshared fork line\nshared fork line 2\n' >"$dir/shared.txt"
	printf 'fork-only fork edited\n' >"$dir/docs/fork-only.md"
	git -C "$dir" add -A
	git -C "$dir" commit -qm conflicted-mixed-commit
	git -C "$dir" checkout -q master
	git -C "$dir" merge -q --no-ff pr-branch -m "Merge pull request #43 from fork/pr-branch"
	git -C "$dir" push -q origin master
	printf '%s %s\n' "$(git -C "$dir" rev-parse master)" "$(git -C "$dir" rev-parse upstream-side)"
}

# make_fake_gh <repo-root> <merge-oid> <pr-number>: canned answers for one
# mirror run against one merged PR.
make_fake_gh() {
	local oid=$2 number=$3
	cat >"$TMP/bin/gh" <<GHSHIM
#!/usr/bin/env bash
case " \$* " in
*" pr view "*)
	cat <<JSON
{"number":$number,"title":"Test PR","state":"MERGED","baseRefName":"master","mergeCommit":{"oid":"$oid"}}
JSON
	exit 0 ;;
*" pr list "*) echo "[]"; exit 0 ;;
*" pr create "*)
	while [ "\$#" -gt 0 ]; do
		if [ "\$1" = "--body-file" ]; then cat "\$2" >/dev/null; fi
		shift
	done
	echo "https://upstream.example.invalid/pull/$number"
	exit 0 ;;
esac
	echo "fake gh: unexpected call: \$*" >&2
	exit 1
GHSHIM
	chmod +x "$TMP/bin/gh"
}

run_sync() {
	# run_sync <repo-dir> <log-path>; writes the exit code to <log-path>.rc
	local dir=$1 log=$2
	(
		cd "$dir" || exit 1
		PATH="$TMP/bin:$PATH" bash "$SYNC" sync --yes
	) >"$log" 2>&1
	echo $? >"$log.rc"
}

run_delta() {
	# run_delta <repo-dir> <log-path>
	local dir=$1 log=$2
	(
		cd "$dir" || exit 1
		PATH="$TMP/bin:$PATH" bash "$MIRROR" delta
	) >"$log" 2>&1
	echo $? >"$log.rc"
}

run_mirror() {
	# run_mirror <repo-dir> <pr-number> <log-path>
	local dir=$1 number=$2 log=$3
	(
		cd "$dir" || exit 1
		PATH="$TMP/bin:$PATH" bash "$MIRROR" mirror "$number"
	) >"$log" 2>&1
	echo $? >"$log.rc"
}

command -v jq >/dev/null 2>&1 || {
	echo "jq is required by the mirror script under test"
	exit 1
}

make_fake_cargo

note "== scenario A: fork-only conflicts resolve, clean paths merge, sync pushes =="
make_repo "$TMP/A" no
run_sync "$TMP/A/repo" "$TMP/A.log"
assert_rc 0 "$(cat "$TMP/A.log.rc")" "A: sync exits 0"
assert_contains "$(cat "$TMP/A.log")" \
	"kept the fork version of the fork-only conflicted file: docs/fork-only.md" \
	"A: fork-only conflict keeps the fork version"
assert_contains "$(cat "$TMP/A.log")" \
	"kept the fork version of the fork-only conflicted file: fork-assets/base.dat" \
	"A: a file under a directory stripe keeps the fork version"
assert_file_equals "$TMP/A/repo/docs/fork-only.md" "fork-only fork" \
	"A: fork-only file content is the fork version"
assert_file_equals "$TMP/A/repo/fork-assets/base.dat" "asset fork" \
	"A: directory-stripe content is the fork version"
assert_file_equals "$TMP/A/repo/clean.txt" "clean base
clean upstream line" \
	"A: clean path takes the normal merge result"
if [ -e "$TMP/A/repo/doomed.txt" ]; then
	echo "FAIL A: fork deletion of the fork-only doomed.txt was not preserved"
	FAILED=1
fi
if [ "$(git -C "$TMP/A/repo" rev-parse master^2)" != "$(git -C "$TMP/A/repo" rev-parse upstream/master)" ]; then
	echo "FAIL A: merge commit lacks upstream as its second parent"
	FAILED=1
fi
if [ "$(git -C "$TMP/A/repo" rev-parse master)" != "$(git -C "$TMP/A/repo" rev-parse origin/master)" ]; then
	echo "FAIL A: origin/master was not updated to the merge commit"
	FAILED=1
fi
if [ -n "$(git -C "$TMP/A/repo" status --porcelain)" ]; then
	echo "FAIL A: working tree is dirty after the sync"
	FAILED=1
fi

note "== scenario B: a shared-path conflict aborts the merge and pushes nothing =="
make_repo "$TMP/B" yes
master_before=$(git -C "$TMP/B/repo" rev-parse master)
run_sync "$TMP/B/repo" "$TMP/B.log"
assert_rc 2 "$(cat "$TMP/B.log.rc")" "B: sync exits 2"
assert_contains "$(cat "$TMP/B.log")" "needs decision: shared.txt" \
	"B: shared path is listed as needing a decision"
assert_contains "$(cat "$TMP/B.log")" \
	"kept the fork version of the fork-only conflicted file: docs/fork-only.md" \
	"B: fork-only path is still resolved before the stop"
assert_contains "$(cat "$TMP/B.log")" "nothing was merged or pushed" \
	"B: the stop explains that nothing was merged or pushed"
if git -C "$TMP/B/repo" rev-parse -q --verify MERGE_HEAD >/dev/null 2>&1; then
	echo "FAIL B: the merge was not aborted (MERGE_HEAD survives)"
	FAILED=1
fi
if [ -n "$(git -C "$TMP/B/repo" status --porcelain)" ]; then
	echo "FAIL B: working tree is dirty after the abort"
	FAILED=1
fi
if [ "$(git -C "$TMP/B/repo" rev-parse master)" != "$master_before" ]; then
	echo "FAIL B: local master moved"
	FAILED=1
fi
if [ "$(git -C "$TMP/B/repo" rev-parse origin/master)" != "$master_before" ]; then
	echo "FAIL B: something was pushed to origin"
	FAILED=1
fi

note "== scenario C: the auto-keep-all regression stays gone =="
# The old behaviour logged 'skipped upstream changes to conflicted file' for
# shared paths and deleted upstream-added content; neither may come back.
assert_lacks "$(cat "$TMP/B.log")" \
	"skipped upstream changes to conflicted file (kept fork): shared.txt" \
	"C: shared conflicts are not auto-kept anymore"

note "== scenario D: the delta mode separates content from stripes =="
# Scenario A's repo is post-sync: its fork side agrees with upstream on every
# shared path, so the candidate is empty and the whole delta is stripes.
run_delta "$TMP/A/repo" "$TMP/A.delta.log"
assert_rc 0 "$(cat "$TMP/A.delta.log.rc")" "D: delta exits 0"
delta_out=$(cat "$TMP/A.delta.log")
assert_contains "$delta_out" "batch candidate, upstream/master..origin/master minus the stripes: 0 path(s)" \
	"D: the candidate count counts content paths only"
assert_contains "$delta_out" "excluded stripe paths (tools/fork-stripes.txt): 4" \
	"D: the excluded count names the stripes"
assert_contains "$delta_out" "A	tools/fork-stripes.txt" \
	"D: the list file itself is excluded"
assert_contains "$delta_out" "M	fork-assets/base.dat" \
	"D: a path under a directory stripe is excluded"
# The candidate section between the two headers is empty here.
content_section=$(sed -n '/batch candidate, upstream/,/excluded stripe paths/p' "$TMP/A.delta.log" | sed '1d;$d')
assert_file_equals /dev/stdin "" "D: the candidate carries no stripe path" <<EXPECT
$content_section
EXPECT

note "== scenario E: the mirror replay never publishes a stripe path =="
mkdir -p "$TMP/E"
make_pr_repo "$TMP/E" >"$TMP/E/pr.shape"
pr_merge_oid=$(cut -d' ' -f1 "$TMP/E/pr.shape")
upstream_sha=$(cut -d' ' -f2 "$TMP/E/pr.shape")
# The delta on the PR repo first: two content paths survive, three stripes
# are excluded.
run_delta "$TMP/E/repo" "$TMP/E.delta.log"
assert_rc 0 "$(cat "$TMP/E.delta.log.rc")" "E: delta exits 0"
edelta=$(cat "$TMP/E.delta.log")
assert_contains "$edelta" "minus the stripes: 2 path(s)" \
	"E: delta keeps the content count"
assert_contains "$edelta" "M	shared.txt" \
	"E: delta keeps the shared content path"
assert_contains "$edelta" "excluded stripe paths (tools/fork-stripes.txt): 3" \
	"E: delta excludes the stripe count"
make_fake_gh "$TMP/E" "$pr_merge_oid" 42
run_mirror "$TMP/E/repo" 42 "$TMP/E.log"
assert_rc 0 "$(cat "$TMP/E.log.rc")" "E: mirror exits 0"
assert_contains "$(cat "$TMP/E.log")" "fork-only commit skipped: fork-only-commit" \
	"E: the all-stripe commit is skipped"
assert_contains "$(cat "$TMP/E.log")" "mirror PR for #42 opened as upstream-sync/pr-42-test-pr" \
	"E: the mirror PR is reported"
branch=refs/heads/upstream-sync/pr-42-test-pr
if ! git --git-dir="$TMP/E/origin.git" show-ref --verify --quiet "$branch"; then
	echo "FAIL E: the replay branch is missing on origin"
	FAILED=1
else
	tree_has() {
		git --git-dir="$TMP/E/origin.git" ls-tree -r --name-only "$branch" | grep -qxF "$1"
	}
	if tree_has "tools/fork-only-tool.sh"; then
		echo "FAIL E: the replay published the stripe path tools/fork-only-tool.sh"
		FAILED=1
	fi
	if tree_has "docs/fork-only.md"; then
		echo "FAIL E: the replay published the stripe path docs/fork-only.md"
		FAILED=1
	fi
	shared_in_replay=$(git --git-dir="$TMP/E/origin.git" show "$branch:shared.txt")
	assert_contains "$shared_in_replay" "shared fork line" \
		"E: the shared change is on the replay branch"
	replay_count=$(git --git-dir="$TMP/E/origin.git" rev-list --count "$upstream_sha..$branch")
	if [ "$replay_count" != "1" ]; then
		echo "FAIL E: the replay carries $replay_count commit(s), want 1"
		FAILED=1
	fi
fi

note "== scenario G: a stripe conflict inside a mixed pick resolves and strips =="
mkdir -p "$TMP/G"
make_pr_conflict_repo "$TMP/G" >"$TMP/G/pr.shape"
pr_merge_oid=$(cut -d' ' -f1 "$TMP/G/pr.shape")
upstream_sha=$(cut -d' ' -f2 "$TMP/G/pr.shape")
make_fake_gh "$TMP/G" "$pr_merge_oid" 43
run_mirror "$TMP/G/repo" 43 "$TMP/G.log"
assert_rc 0 "$(cat "$TMP/G.log.rc")" "G: mirror exits 0"
assert_contains "$(cat "$TMP/G.log")" "mirror PR for #43 opened as upstream-sync/pr-43-test-pr" \
	"G: the mirror PR is reported"
branch=refs/heads/upstream-sync/pr-43-test-pr
if ! git --git-dir="$TMP/G/origin.git" show-ref --verify --quiet "$branch"; then
	echo "FAIL G: the replay branch is missing on origin"
	FAILED=1
else
	tree_has_g() {
		git --git-dir="$TMP/G/origin.git" ls-tree -r --name-only "$branch" | grep -qxF "$1"
	}
	if tree_has_g "docs/fork-only.md"; then
		echo "FAIL G: the conflicted stripe path stayed in the replay"
		FAILED=1
	fi
	if tree_has_g "tools/fork-only-tool.sh"; then
		echo "FAIL G: the cleanly applied stripe path stayed in the replay"
		FAILED=1
	fi
	shared_in_replay=$(git --git-dir="$TMP/G/origin.git" show "$branch:shared.txt")
	assert_contains "$shared_in_replay" "shared fork line 2" \
		"G: the shared changes of the conflicted commit are on the replay branch"
	replay_count=$(git --git-dir="$TMP/G/origin.git" rev-list --count "$upstream_sha..$branch")
	if [ "$replay_count" != "2" ]; then
		echo "FAIL G: the replay carries $replay_count commit(s), want 2"
		FAILED=1
	fi
fi

note "== scenario F: a malformed list dies loudly =="
# check_bad_list <kind> <bad-entry>: the entry goes first in the list, so the
# duplicate case collides with the shared list below it.
check_bad_list() {
	local kind=$1 entry=$2 dir="$TMP/F/repo"
	rm -rf "$TMP/F"
	mkdir -p "$dir/tools" "$dir/docs"
	git_init_config "$dir"
	write_stripes "$dir" "$entry"
	printf 'x\n' >"$dir/docs/fork-only.md"
	printf 'y\n' >"$dir/clean.txt"
	git -C "$dir" add -A
	git -C "$dir" commit -qm base
	git -C "$dir" clone -q --bare . "$TMP/F/origin.git"
	git -C "$dir" clone -q --bare . "$TMP/F/upstream.git"
	git -C "$dir" remote add origin "$TMP/F/origin.git"
	git -C "$dir" remote add upstream "$TMP/F/upstream.git"
	git -C "$dir" push -q origin master
	git -C "$dir" push -q upstream master:master
	run_delta "$dir" "$TMP/F.log"
	assert_rc 1 "$(cat "$TMP/F.log.rc")" "F: delta exits 1 on $kind"
	assert_contains "$(cat "$TMP/F.log")" "fork-stripes:" "F: the diagnosis is printed ($kind)"
}
check_bad_list duplicate "docs/fork-only.md"
check_bad_list tab "$(printf 'with\ttab')"
check_bad_list cr "$(printf 'with\rcr')"
check_bad_list glob "docs/*"
check_bad_list absolute "/abs/path"
check_bad_list words "two words"

if [ "$FAILED" -eq 0 ]; then
	note "all fork-sync tests passed"
	exit 0
fi
note "fork-sync tests FAILED"
exit 1
