"""smssboot - the kernel's hand-off to the session manager (kernel/src/process/smss.rs): with the
kernel option `smss`, the boot starts \\WINNT\\system32\\smss.exe (userland/smss) as its one user
process instead of the command line's programs, as Windows 2000's phase 1 starts
\\SystemRoot\\System32\\smss.exe. smss.md slice K1: smss is a skeleton that reports its command line
on the debugger's channel (DbgPrint, the debug port's `F2K: debug:` lines) and waits for ever.

- The hand-off: smss's report shows Windows 2000's command line, the boot stays up (no STOP line
  and no process end for a while after the report), and no leg starts.
- smss.exe missing: 0x6F SESSION3_INITIALIZATION_FAILED, with the file's status.
- smss ending: 0x71 SESSION5_INITIALIZATION_FAILED, with its exit status. F2K's own native test
  program nativehello.exe (tests/core/nativehello: it ends with 0x2A) stands in for smss.exe.

Each boot runs a copy of the disk with \\WINNT\\system32\\smss.exe as the case needs it (the disk's
own is replaced or removed). sminfo (tests/ntdll/sminfo, test_sminfo.py) is the capturable side.

    uv run pytest tests/core/test_smssboot.py
"""
from __future__ import annotations

import re
import subprocess
import time
from pathlib import Path

import pytest

import f2kboot

SMSS = f2kboot.BUILT_PROGRAMS / "smss.exe"
NATIVEHELLO = f2kboot.BUILT_PROGRAMS / "nativehello.exe"
SMSS_ON_DISK = f"{f2kboot.SYSTEM_DIRECTORY}smss.exe"
OPTION = "smss"
# smss's report: its command line, Windows 2000's.
REPORT = r"smss: command line: \SystemRoot\System32\smss.exe"
# How long the boot must stay up after smss's report, on the wall clock.
STAYS_UP = 1.0
TIMEOUT = 20.0
STOP = re.compile(r"^STOP: (0x[0-9A-F]{8}) \((0x[0-9A-F]{8}), (?:0x[0-9A-F]{8}, ){2}0x[0-9A-F]{8}\) (\w+)$")
FORBIDS = ["KERNEL PANIC", "CPU EXCEPTION", "STOP: ", "F2K: process 1 of", "exited"]


def disk_with_smss(build: f2kboot.Build, image: Path | None, path: Path) -> Path:
    """A copy of `build`'s disk at `path` whose \\WINNT\\system32\\smss.exe is `image` (none: no
    smss.exe at all)."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(build.disk.read_bytes())
    volume = f"{path}{f2kboot.PARTITION}"
    # The disk's own copy goes first (`make disk SMSS=0` has none: nothing to delete then).
    subprocess.run(["mdel", "-i", volume, SMSS_ON_DISK], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if image is not None:
        subprocess.run(["mcopy", "-i", volume, str(image), SMSS_ON_DISK],
                       check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return path


def boot_smss(builder, log_path: Path, boot_timeout, image: Path | None, done) -> tuple[str, str]:
    """The `smss` boot of the kernel on a copy of the disk with `image` as smss.exe (see
    `disk_with_smss`), until `done(log)`."""
    build = builder([])
    variant = disk_with_smss(build, image, f2kboot.WORK / "variants" / f"{log_path.stem}.img")
    try:
        return f2kboot.boot(
            f2kboot.Build(build.kernel, variant), image="kernel", memory=f2kboot.RAM_MEMORY,
            log_path=log_path, kernel_options=OPTION, needs=[], done=done,
            timeout=boot_timeout(TIMEOUT),
        )
    finally:
        variant.unlink(missing_ok=True)


def reports(log: str) -> list[str]:
    """smss's lines on the debugger's channel."""
    return [line.split("debug: ", 1)[1] for line in f2kboot.lines_of(log) if "debug: smss:" in line]


def stop_of(log: str) -> re.Match[str] | None:
    return next((match for line in f2kboot.lines_of(log) if (match := STOP.match(line))), None)


@pytest.mark.kernel
def test_the_kernel_hands_off_to_smss(builder, log_path, boot_timeout):
    """smss's report with Windows 2000's command line, then the boot stays up: no stop, no end."""
    assert SMSS.exists(), f"{SMSS} is missing: `make userland` builds and copies it"
    seen: list[float] = []

    def stayed_up(log: str) -> bool:
        if stop_of(log) is not None:
            return True
        if not reports(log):
            return False
        if not seen:
            seen.append(time.monotonic())
        return time.monotonic() - seen[0] >= STAYS_UP

    log, stopped = boot_smss(builder, log_path, boot_timeout, SMSS, stayed_up)
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    assert reports(log) == [REPORT], f"smss's reports: {reports(log)} {context}"
    status, detail = f2kboot.Expectation(expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"smss's boot: {detail} {context}"
    assert stopped == "done", context


# The cases that stop: smss.exe as each has it, and the STOP line's code, first parameter and name.
STOPS = {
    # The file is not on the volume: STATUS_OBJECT_NAME_NOT_FOUND.
    "missing": (None, "0x0000006F", "0xC0000034", "SESSION3_INITIALIZATION_FAILED"),
    # nativehello ends at once with 0x2A.
    "ended": (NATIVEHELLO, "0x00000071", "0x0000002A", "SESSION5_INITIALIZATION_FAILED"),
}


@pytest.mark.kernel
@pytest.mark.parametrize("case", list(STOPS))
def test_the_kernel_stops_when_smss_fails(builder, log_path, boot_timeout, case):
    """smss not started, or ended: the stop phase 1 makes, its status first."""
    image, code, status, name = STOPS[case]
    if image is not None:
        assert image.exists(), f"{image} is missing: `make userland` builds and copies it"
    log, stopped = boot_smss(builder, log_path, boot_timeout, image, lambda log: stop_of(log) is not None)
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    match = stop_of(log)
    assert match is not None, f"no STOP line {context}"
    assert match.groups() == (code, status, name), f"{match.group(0)} {context}"
