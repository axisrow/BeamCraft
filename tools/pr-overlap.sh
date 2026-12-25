#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Name the open fork pull requests that write where a planned change wants to
# write, so overlapping work is stacked or moved to another zone before a
# worker starts, instead of meeting at its first merge of master (issue #737,
# measure D1). Read-only: one query through gh; nothing is written.
#
# Usage:
#   bash tools/pr-overlap.sh <pathspec> [<pathspec> ...]
#
# A pathspec is a file, a directory (everything below it) or a shell glob
# (`tools/*.sh`, `docs/**`). For a branch that already has commits:
#   bash tools/pr-overlap.sh $(git diff --name-only origin/master...HEAD)
# GitHub lists the first 100 files of one pull request; a larger one is
# compared on those. The pull request of the calling branch names itself.
#
# Exit codes: 0 no open pull request overlaps, 1 at least one does,
# 2 usage or environment.

set -euo pipefail

EXIT_OVERLAP=1
EXIT_ENV=2
FORK_REPO="axisrow/BeamCraft"

[ $# -ge 1 ] || {
	echo "usage: bash tools/pr-overlap.sh <pathspec> [<pathspec> ...]" >&2
	exit $EXIT_ENV
}

prs=$(gh pr list --repo "$FORK_REPO" --state open --limit 200 --json number,headRefName,files) || {
	echo "pr-overlap: cannot list the open pull requests of $FORK_REPO (gh auth?)" >&2
	exit $EXIT_ENV
}

# One line per changed file that lies under a pathspec: number, branch, path.
# A directory matches everything below it, with or without its trailing slash;
# a glob in a pathspec stays a pattern, so the case word is left unquoted.
hits=$(printf '%s\n' "$prs" |
	jq -r '.[] | .number as $number | .headRefName as $branch | .files[] |
		"\($number)\t\($branch)\t\(.path)"' |
	while IFS=$'\t' read -r number branch path; do
		for raw in "$@"; do
			spec=${raw%/}
			case $path in
			$spec | $spec/*)
				printf '#%s %s: %s\n' "$number" "$branch" "$path"
				break
				;;
			esac
		done
	done | LC_ALL=C sort -u) || {
	echo "pr-overlap: cannot read the pull request list" >&2
	exit $EXIT_ENV
}

open=$(printf '%s\n' "$prs" | jq length)
if [ -z "$hits" ]; then
	echo "pr-overlap: no open pull request writes in the requested paths ($open open)"
	exit 0
fi
printf '%s\n' "$hits"
found=$(printf '%s\n' "$hits" | cut -d' ' -f1 | sort -u | wc -l | tr -d ' ')
echo "pr-overlap: overlapping: $found of $open open pull requests. Stack the work or choose another zone."
exit $EXIT_OVERLAP
