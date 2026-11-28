#!/bin/sh
# Copy-paste detection over F2K's Rust sources (jscpd, its config in jscpd.json): fails on any
# clone. An accepted duplicate is marked in the code, one side wrapped in
# // jscpd:ignore-start: <why> ... // jscpd:ignore-end, or a whole generated file listed under
# "ignore" in jscpd.json. The reports land in target/jscpd/ (json and html).
#
# jscpd (a Rust crate) is built on first use with cargo install --locked into target/tools/jscpd/
# and reused while it is the pinned version; nothing is installed globally.
set -eu

JSCPD_VERSION=5.4.3

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
cd "$root"

tools="$root/target/tools/jscpd"
jscpd="$tools/bin/jscpd"
if [ ! -x "$jscpd" ] || [ "$(cat "$tools/version" 2>/dev/null)" != "$JSCPD_VERSION" ]; then
    echo "dup: building jscpd $JSCPD_VERSION into target/tools/jscpd (cargo install --locked)"
    rm -rf "$tools"
    cargo install --quiet --locked --version "$JSCPD_VERSION" --root "$tools" jscpd
    echo "$JSCPD_VERSION" > "$tools/version"
fi
out="$root/target/jscpd"
mkdir -p "$out"

"$jscpd" -c "$here/jscpd.json" -r console,json,html -o "$out" .

clones=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["statistics"]["total"]["clones"])' "$out/jscpd-report.json")
if [ "$clones" -ne 0 ]; then
    cat >&2 <<MSG
dup: FAIL: $clones duplicated block(s) (listed above; side by side in target/jscpd/jscpd-report.html).
  Factor the copy out. If a duplicate is deliberate, wrap one side in
  // jscpd:ignore-start: <why> ... // jscpd:ignore-end (one line saying why).
MSG
    exit 1
fi
echo "dup: no duplicated code"
