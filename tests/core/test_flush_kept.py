"""flush kept - a file FlushFileBuffers flushed is on the disk when the machine ends without a shutdown.

FlushFileBuffers sends a file's written bytes, then its directory entry and the FAT, to the medium
before it returns (Windows 2000's FastFat: FatCommonFlushBuffers), whatever the cache still holds.
The test boots F2K's own flushkept.exe (tests/screens/flushkept) on a kept copy of the disk with it
added (`f2kboot.boot`'s `kept`: the image itself attached, no snapshot): it writes \\FLUSHED.TMP,
70,000 bytes in 1,000-byte writes, flushes it, prints one line and sleeps with the handle open. The
harness ends QEMU as soon as the line shows: no cleanup, no close, no shutdown. The host then reads
the image with mtools: the file's bytes, which mtype reads by the directory entry's size along the
FAT's chain, and the chain's length, exactly the clusters that size needs.

A file written without a flush is asserted neither way (fs-cache plan §9a, item 7): on Windows 2000
whether its bytes reached the disk depends on the lazy writer's timing.

    uv run pytest tests/core/test_flush_kept.py
"""
from __future__ import annotations

import re
import struct
import subprocess
from pathlib import Path

import pytest

import f2kboot

FLUSHKEPT = f2kboot.BUILT_PROGRAMS / "flushkept.exe"
COMMAND_LINE = r"WINNT\system32\flushkept.exe"
FLUSHED = "FLUSHED.TMP written and flushed: yes"
FILE = "::/FLUSHED.TMP"
SIZE = 70_000
TIMEOUT = 30.0
FORBIDS = ["KERNEL PANIC", "F2K: object audit FAILED", "CPU EXCEPTION"]


def pattern(size: int) -> bytes:
    """What flushkept writes: byte n is n % 251 + 1."""
    return bytes(n % 251 + 1 for n in range(size))


def mtools(*command: str) -> str:
    return subprocess.run(command, check=True, capture_output=True).stdout.decode("latin-1")


def cluster_bytes(image: Path) -> int:
    """The volume's cluster size, from its boot sector."""
    with open(image, "rb") as file:
        file.seek(f2kboot.PARTITION_OFFSET + 11)
        bytes_per_sector, per_cluster = struct.unpack("<HB", file.read(3))
    return bytes_per_sector * per_cluster


def chain_length(image: Path, path: str) -> int:
    """How many clusters the FAT chains for `path`: mshowfat's runs (`<first-last>` or `<one>`)."""
    shown = mtools("mshowfat", "-i", f"{image}{f2kboot.PARTITION}", path)
    runs = re.findall(r"<(\d+)(?:-(\d+))?>", shown)
    assert runs, f"mshowfat shows no chain: {shown!r}"
    return sum(int(last or first) - int(first) + 1 for first, last in runs)


@pytest.fixture
def kept(builder, log_path):
    """The build, and a private copy of its disk with flushkept.exe added, removed after the test."""
    build = builder([])
    assert FLUSHKEPT.exists(), f"{FLUSHKEPT} is missing: `make userland` builds and copies it"
    path = f2kboot.disk_with_programs(build, [FLUSHKEPT], f2kboot.WORK / "variants" / f"{log_path.stem}-kept.img")
    try:
        yield build, path
    finally:
        path.unlink(missing_ok=True)


@pytest.mark.kernel
def test_a_flushed_file_survives_the_machine_s_sudden_end(kept, log_path, boot_timeout):
    """flushkept's file, flushed with its handle still open, then QEMU ended: its bytes, size and
    cluster chain are on the image."""
    build, disk = kept
    log, stopped = f2kboot.boot(
        f2kboot.Build(build.kernel, disk),
        image="kernel",
        cmdline=COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        memory=f2kboot.RAM_MEMORY,
        kept=disk,
        log_path=log_path,
        timeout=boot_timeout(TIMEOUT),
        done=lambda log: FLUSHED in f2kboot.lines_of(log) or "KERNEL PANIC" in log,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    status, detail = f2kboot.Expectation(expects=[*f2kboot.BOOT_CHECKS, FLUSHED], ordered=True,
                                         forbids=FORBIDS).check(log)
    assert status == "pass", f"flushkept's boot: {detail} {context}"
    assert not any(f2kboot.TEARDOWN.match(line) for line in f2kboot.lines_of(log)), \
        f"flushkept ended before the machine did {context}"
    data = mtools("mtype", "-i", f"{disk}{f2kboot.PARTITION}", FILE).encode("latin-1")
    assert len(data) == SIZE, f"the directory entry's size: {len(data)} {context}"
    assert data == pattern(SIZE), f"the file's bytes differ from what was written {context}"
    needed = -(-SIZE // cluster_bytes(disk))
    assert chain_length(disk, FILE) == needed, f"the FAT's chain is not the {needed} clusters the size needs {context}"
