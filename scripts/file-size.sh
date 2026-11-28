#!/bin/sh
# The Rust file-size limit (make file-size): you touch it, you fix it. Every Rust file this branch
# creates or changes, tests included, may run to $1 lines: committed since the branch left master,
# staged, unstaged or untracked (ignored files aside). A file nobody touches keeps its length, so
# the longer files that predate the limit shrink as work reaches them, never in a batch.
# The base is where the branch left master, so what master changed since does not count here.
set -eu
max=$1
base=$(git merge-base HEAD master 2>/dev/null || git rev-parse HEAD)
{
	git diff --name-only --diff-filter=d "$base" -- '*.rs'
	git ls-files --others --exclude-standard -- '*.rs'
} | sort -u | while IFS= read -r f; do
	[ -f "$f" ] && wc -l <"$f" | sed "s|^ *||; s|\$| $f|"
done | awk -v max="$max" '
	{ n++; if ($1 > max) { print "file-size: " $2 " has " $1 " lines (limit " max "): split it, you touched it"; bad = 1 } }
	END { if (bad) exit 1; print "file-size: no touched Rust file over " max " lines (" n + 0 " touched)" }'
