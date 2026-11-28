"""mapshare - the views of one file share its pages: mapshare.exe (beside this test), F2K's own.

Windows 2000 keeps one data control area per file, which every mapping of the file shares, so two
views of one file — through one mapping, through two, or from another process — see each other's
writes at once, a FILE_MAP_COPY view's writes stay its own, and WriteFile's bytes show in every view.
mapshare makes a 16-page file and checks each of these through its views and a child process of its
own (`mapshare child`), which writes a page and ends with its view mapped. A write view's unmap, and
its process's end, write back only the pages the view wrote: the kernel's debug port says how many,
one of 16 for each of the three write views. The disk the tests boot leaves mapshare.exe out, so the
boot attaches a copy of it with the program added (`f2kboot.disk_with_programs`); the kernel option
`redirected` puts its standard output on COM1, as a corpus program's.

    uv run pytest tests/screens/mapshare/test_mapshare.py
"""
from __future__ import annotations

import pytest

import f2kboot

MAPSHARE = f2kboot.BUILT_PROGRAMS / "mapshare.exe"
COMMAND_LINE = r"WINNT\system32\mapshare.exe"
EXPECTED = [
    "the file made, 16 pages written: yes",
    "the first view reads the file's pages: yes",
    "the second view sees the first's write: yes",
    "the first view sees the second's write: yes",
    "a second mapping of the file sees both writes: yes",
    "a copy view's write stays its own: yes",
    "WriteFile shows in the views at once: yes",
    "the child saw both writes: exit code 0",
    "the child's write shows in the views: yes",
    "the child's end wrote its page to the file: yes",
    "the second view's unmap wrote its page: yes",
    "the first view's unmap wrote its page: yes",
    "a mapping made again sees the file: yes",
    "the file deleted: yes",
]
# Each write view wrote one page of its 16: the child's (at its process's end), then the second
# view's, then the first's.
WRITE_BACK = "F2K: section: a write view's unmap wrote 1 of its 16 pages"
TIMEOUT = 30.0


def tree_ended(log: str) -> bool:
    """Whether mapshare and its child have ended: the teardown audit follows the whole tree."""
    return any(f2kboot.TEARDOWN.match(line) for line in f2kboot.lines_of(log)) or "KERNEL PANIC" in log


@pytest.mark.kernel
def test_views_of_one_file_share_its_pages(builder, log_path, boot_timeout):
    """Every view of the file sees every other's writes at once, a copy view's stay its own, and
    each write view's unmap writes back the one page it wrote; mapshare ends with 0."""
    build = builder([])
    assert MAPSHARE.exists(), f"{MAPSHARE} is missing: `make userland` builds and copies it"
    log, stopped = f2kboot.boot_with_programs(
        build, [MAPSHARE], log_path,
        cmdline=COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=tree_ended,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    lines, code = f2kboot.program_output(log)
    assert lines == EXPECTED, f"mapshare's lines differ {context}"
    assert code == 0, f"mapshare's exit code {code} {context}"
    write_backs = [line for line in f2kboot.lines_of(log) if line.startswith("F2K: section:")]
    assert write_backs == [WRITE_BACK] * 3, f"the write-backs differ {context}"
