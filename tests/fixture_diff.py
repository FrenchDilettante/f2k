#!/usr/bin/env python3
"""fixture_diff.py - diff one section's block between the last QEMU run and the capture.

When an un-pended (or failing) block mismatches, this pulls the section's block out of the
fixture's latest QEMU log (target/qemu/logs/<fixture>.log) and out of the captured
tests/<group>/<fixture>/output.txt and shows the differing lines, so the comparison is one
command instead of hand-rolled awk/sed.

Usage:
  uv run python tests/fixture_diff.py <fixture> <section> [--group <group>]

<fixture> is the fixture directory name; --group defaults to user32. The log block starts at
"== <section>" (or ">>> <fixture>.exe <section>" in the capture) and ends at the next ">>>" /
"<<<" / EOF. Exit 0 when the blocks match, 1 with the diff when they differ.
"""

import difflib
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent


def block(lines: list[str], start_mark: str, section: str) -> list[str]:
    out, inside = [], False
    for line in lines:
        text = line.rstrip("\r\n")
        if not inside:
            if text == start_mark:
                inside = True
            continue
        if text.startswith((">>>", "<<<")):
            break
        if text == f"== {section}":
            continue
        # In the QEMU log the next section starts at its own "== name" line.
        if text.startswith("== "):
            break
        # The log interleaves the harness's own lines; the capture has none of them.
        if text.startswith(("F2K: ", "--- f2kboot")):
            continue
        out.append(text)
    return out


def main() -> int:
    args = sys.argv[1:]
    group = "user32"
    if "--group" in args:
        at = args.index("--group")
        group = args[at + 1]
        del args[at:at + 2]
    fixture, section = args
    log = (REPO / "target/qemu/logs" / f"{fixture}.log").read_text(errors="replace").splitlines()
    cap = (REPO / "tests" / group / fixture / "output.txt").read_text(errors="replace").splitlines()
    got = block(log, f"== {section}", section)
    want = block(cap, f">>> {fixture}.exe {section}", section)
    if not got:
        print(f"no block for {section!r} in the log; ran the suite recently?")
        return 1
    if not want:
        print(f"no captured block for {section!r} in output.txt")
        return 1
    if got == want:
        print(f"{fixture}[{section}]: match ({len(got)} lines)")
        return 0
    diff = difflib.unified_diff(want, got, "captured", "f2k", lineterm="")
    print("\n".join(diff))
    return 1


if __name__ == "__main__":
    sys.exit(main())
