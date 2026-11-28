"""boot log - the kernel's log file, \\WINNT\\f2klog.txt on the boot volume (kernel/src/log/file.rs),
written only under the `bootlog` kernel option (Windows' `/BOOTLOG`, which writes ntbtlog.txt
there).

Both tests boot endsess's companion endkid on a kept copy of the disk (`f2kboot.kept_disk`: the
image itself attached, no snapshot), the kernel through QEMU's Multiboot loader: a program with a
window that asks for a shutdown, answers WM_QUERYENDSESSION TRUE, and is ended; the machine's end
follows (NtShutdownSystem: "It is now safe to turn off your computer."). The host then reads the
image with mtools.

- Under `bootlog`, on a disk whose \\WINNT\\f2klog.txt an earlier boot left past 256 KiB: that file
  is now \\WINNT\\f2klog.old, unchanged, and a new f2klog.txt holds this boot alone: the boot's
  header, the hardware summary (the processor, the memory, the boot disk, the display), the
  system's events (the subsystems, the paging file, win32k's start on demand and its fonts), and
  the shutdown's first line last, every line `YYYY-MM-DD hh:mm:ss.mmm tag: text` with CRLF ends.
  Nothing a program does is there: not endkid's own lines, not its end. The volume is left clean.
- Without it, the default: the volume is the one the boot found, byte for byte, and COM1 says so
  ("volume unchanged since its mount"): the tests that count a volume's free clusters see no log.

    uv run pytest tests/core/test_bootlog.py
"""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

import pytest

import f2kboot

CMDLINE = "CORPUS\\endkid.exe yes shutdown"
SAFE_TO_TURN_OFF = "It is now safe to turn off your computer."
TIMEOUT = 60.0
LOG = "::/WINNT/f2klog.txt"
OLD = "::/WINNT/f2klog.old"
HEADER = re.compile(r"^=== F2K boot \d{4}-\d\d-\d\d \d\d:\d\d:\d\d ===$")
LINE = re.compile(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3} ([a-z0-9]+): (.+)$")
# The summary, in its order, as each line's text starts.
SUMMARY = ("cpu: ", "memory: ", "disk: boot volume FAT32, ", "display: VGA text mode, 80x25")
# The system's events this boot logs, as each line's text starts.
EVENTS = ("subsystems: ", "paging file: ", "subsystems started on demand: ", "win32k: 0 fonts loaded")
# What a program's lines, or its end, would show: none belongs in the file.
PROGRAM_TEXT = ("endkid", "exited", "debug:", "unhandled exception", "ring 3", "teardown", "image loaded")
# An earlier boot's file, past the 256 KiB the open sets aside.
EARLIER = b"2000-01-01 00:00:00.000 boot: an earlier boot\r\n" * 6000


def mtools(*command: str) -> bytes:
    return subprocess.run(command, check=True, capture_output=True).stdout


def read_file(disk: Path, path: str) -> bytes:
    """The file `path` names on the disk image `disk`'s volume, as it is."""
    return mtools("mtype", "-i", f"{disk}{f2kboot.PARTITION}", path)


def boot_endkid(build: f2kboot.Build, disk: Path, log_path: Path, timeout: float,
                kernel_options: str = "") -> str:
    """endkid's boot on the kept disk `disk`, to the machine's end; its COM1 log."""
    log, stopped = f2kboot.boot(
        f2kboot.Build(build.kernel, disk), image="kernel", cmdline=CMDLINE, kernel_options=kernel_options,
        memory=f2kboot.RAM_MEMORY, kept=disk, log_path=log_path, timeout=timeout,
        done=lambda log: SAFE_TO_TURN_OFF in log,
    )
    expectation = f2kboot.Expectation(
        expects=[*f2kboot.BOOT_CHECKS, "F2K: teardown audit: frame database ok", "F2K: shutdown: ShutdownNoReboot",
                 SAFE_TO_TURN_OFF],
        ordered=True, forbids=["KERNEL PANIC", "FAILED", "CPU EXCEPTION", "STOP: 0x"])
    status, detail = expectation.check(log)
    assert status == "pass", f"{detail} (stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    return log


@pytest.mark.kernel
def test_bootlog_writes_the_system_s_events_and_sets_the_old_file_aside(builder, log_path, boot_timeout):
    """The earlier file set aside whole; the new one: header, summary, events, the shutdown last,
    no program's line; the volume clean."""
    build = builder([])
    with f2kboot.kept_disk(build, f2kboot.WORK / "variants" / f"{log_path.stem}-kept.img") as disk:
        earlier = f2kboot.WORK / "variants" / f"{log_path.stem}-f2klog.txt"
        earlier.write_bytes(EARLIER)
        try:
            mtools("mcopy", "-i", f"{disk}{f2kboot.PARTITION}", str(earlier), LOG)
        finally:
            earlier.unlink(missing_ok=True)
        log = boot_endkid(build, disk, log_path, boot_timeout(TIMEOUT), "bootlog")
        context = f2kboot.failure_context(log_path, log)
        assert read_file(disk, OLD) == EARLIER, f"f2klog.old is not the earlier file\n{context}"
        text = read_file(disk, LOG).decode("utf-8")
        assert text.endswith("\r\n") and "\n" not in text.replace("\r\n", ""), f"not CRLF lines:\n{text}"
        lines = text.split("\r\n")[:-1]
        shown = f"--- f2klog.txt ---\n{text}\n{context}"
        assert HEADER.match(lines[0]), f"no header first\n{shown}"
        parsed = [LINE.match(line) for line in lines[1:]]
        assert all(parsed), f"a line not `time tag: text`: {lines[1 + parsed.index(None)]!r}\n{shown}"
        texts = [f"{match[1]}: {match[2]}" if not match[2].startswith(f"{match[1]}: ") else match[2]
                 for match in parsed]
        for want, got in zip(SUMMARY, texts):
            assert got.startswith(want), f"the summary: {got!r} for {want!r}\n{shown}"
        for event in EVENTS:
            assert any(event in got for got in texts), f"no {event!r} line\n{shown}"
        assert texts[-1] == "shutdown: ShutdownNoReboot", f"the shutdown's line is not last\n{shown}"
        program = [got for got in texts if any(word in got.lower() for word in PROGRAM_TEXT)]
        assert not program, f"a program's line in the file: {program}\n{shown}"
        volume = f2kboot.read_volume(disk)
        assert volume.clean and volume.fsinfo_free == volume.free, f"the volume after: {volume}\n{context}"


@pytest.mark.kernel
def test_without_bootlog_the_volume_is_unchanged(builder, log_path, boot_timeout):
    """No `bootlog`: the image is the one the boot found, and COM1 says the volume was not changed."""
    build = builder([])
    with f2kboot.kept_disk(build, f2kboot.WORK / "variants" / f"{log_path.stem}-kept.img") as disk:
        before = hashlib.sha256(disk.read_bytes()).hexdigest()
        log = boot_endkid(build, disk, log_path, boot_timeout(TIMEOUT))
        context = f2kboot.failure_context(log_path, log)
        assert "F2K: shutdown: volume unchanged since its mount" in log, context
        assert hashlib.sha256(disk.read_bytes()).hexdigest() == before, f"the image changed\n{context}"
