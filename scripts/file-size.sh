#!/bin/sh
# The Rust file-size limit (make file-size). Every Rust file in the tree, tests included: tracked,
# staged or untracked (ignored files aside). A file this branch's base on master already has may
# run to $1 lines (the ratchet, lowered as the longest files are split); a new one, absent from
# that base, to $2 (the goal). The base is where the branch left master, so a file master has split
# since does not count as new on an older branch.
set -eu
old_max=$1
new_max=$2
base=$(git merge-base HEAD master 2>/dev/null || git rev-parse HEAD)
{
	git ls-tree -r --name-only "$base" | grep '\.rs$' | sed 's/^/known /'
	git ls-files -z --cached --others --exclude-standard -- '*.rs' |
		xargs -0 wc -l | grep -v ' total$' | sed 's/^ *//; s/^/lines /'
} | awk -v old="$old_max" -v new="$new_max" '
	$1 == "known" { known[$2] = 1; next }
	$1 == "lines" {
		if ($3 in known) { max = old; kind = "" } else { max = new; kind = "new file " }
		if ($2 > max) { print "file-size: " kind $3 " has " $2 " lines (limit " max ")"; bad = 1 }
	}
	END { if (bad) exit 1; print "file-size: no Rust file over " old " lines, no new one over " new }'
