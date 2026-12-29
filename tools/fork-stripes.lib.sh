#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# The shared reader for tools/fork-stripes.txt, the one list of the fork-only
# stripe paths. tools/fork-sync.sh reads it from HEAD, tools/upstream-mirror.sh
# from origin/master (its replay tree is upstream's, which carries no stripe
# paths), and the mirror's delta mode from origin/master as well. One parser,
# one matcher: the three readers cannot drift apart.
#
# Interface:
#   fork_stripes_read <ref>   print the entries, one per line, to stdout;
#                             print a diagnosis to stderr and return 1 when
#                             the ref lacks the list or a line is malformed.
#   fork_stripes_use <ref>    fork_stripes_read into STRIPE_LIST (newline-
#                             separated) or return 1 after the diagnosis.
#   path_is_stripe <path>     0 when <path> equals a list entry or lies below
#                             one; entries name a file or a directory and no
#                             glob is honoured.

fork_stripes_read() {
    local ref=$1 raw line seen=""
    git cat-file -e "$ref:tools/fork-stripes.txt" 2>/dev/null || {
        echo "fork-stripes: $ref carries no tools/fork-stripes.txt" >&2
        return 1
    }
    raw="$(git show "$ref:tools/fork-stripes.txt")" || {
        echo "fork-stripes: cannot read tools/fork-stripes.txt from $ref" >&2
        return 1
    }
    while IFS= read -r line; do
        case $line in
            '#'*) continue ;;
            '') continue ;;
            *[[:space:]]*)
                echo "fork-stripes: whitespace in list entry: $line" >&2
                return 1
                ;;
            / | /*)
                echo "fork-stripes: absolute list entry: $line" >&2
                return 1
                ;;
            */)
                echo "fork-stripes: trailing slash on list entry: $line" >&2
                return 1
                ;;
            *'*'* | *'?'* | *'['*)
                echo "fork-stripes: glob metacharacter in list entry: $line" >&2
                return 1
                ;;
        esac
        case $seen in
            *"$line"$'\n'*)
                echo "fork-stripes: duplicate list entry: $line" >&2
                return 1
                ;;
        esac
        seen="$seen$line"$'\n'
    done <<LIST_RAW
$raw
LIST_RAW
    if [ -z "$seen" ]; then
        echo "fork-stripes: the list in $ref names no path" >&2
        return 1
    fi
    printf '%s' "$seen"
}

fork_stripes_use() {
    STRIPE_LIST="$(fork_stripes_read "$1")" || return 1
}

path_is_stripe() {
    local entry
    # shellcheck disable=SC2086  # newline-separated entries, list only
    for entry in $STRIPE_LIST; do
        if [ "$1" = "$entry" ]; then
            return 0
        fi
        case $1 in
            "$entry"/*) return 0 ;;
        esac
    done
    return 1
}
