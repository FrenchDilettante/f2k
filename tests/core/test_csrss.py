"""csrss - the console subsystem's process as a real process (the session-manager plan's S3a):
userland/csrss's csrss.exe, a native image (ntdll alone), started as a boot's command-line
program in a boot without smss, from the disk's own copy (\\WINNT\\system32\\csrss.exe, which
`make disk` carries beside smss.exe). At its start it announces its command line on the
debugger's channel (DbgPrint, the debug port's `F2K: debug:` lines, as smss's own reports are),
then waits for ever: the boot stays up (no STOP line and no process end for a while after the
announcement).

    uv run pytest tests/core/test_csrss.py
"""
from __future__ import annotations

import time

import pytest

import f2kboot

CSRSS = f2kboot.BUILT_PROGRAMS / "csrss.exe"
COMMAND_LINE = r"WINNT\system32\csrss.exe"
# csrss's announcement, in order: its command line.
REPORTS = [r"csrss: command line: WINNT\system32\csrss.exe"]
# How long the boot must stay up after csrss's announcement, on the wall clock.
STAYS_UP = 1.0
TIMEOUT = 20.0
FORBIDS = ["KERNEL PANIC", "CPU EXCEPTION", "STOP: ", "exited", "ended by fault"]


@pytest.mark.kernel
def test_csrss_announces_itself_and_waits(builder, log_path, boot_timeout):
    """csrss's announcement on the debugger's channel, then the boot stays up: no stop, no
    end."""
    build = builder([])
    assert CSRSS.exists(), f"{CSRSS} is missing: `make userland` builds and copies it"
    seen: list[float] = []

    def stayed_up(log: str) -> bool:
        if "STOP: " in log:
            return True
        if any(f2kboot.END.match(line) for line in f2kboot.lines_of(log)):
            return True
        if not any(f"debug: {report}" in line for line in f2kboot.lines_of(log)
                   for report in REPORTS):
            return False
        if not seen:
            seen.append(time.monotonic())
        return time.monotonic() - seen[0] >= STAYS_UP

    log, stopped = f2kboot.boot(
        build, image="kernel",
        cmdline=COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        log_path=log_path,
        timeout=boot_timeout(TIMEOUT),
        done=stayed_up,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    reported = [line.split("debug: ", 1)[1] for line in f2kboot.lines_of(log)
                if "debug: csrss:" in line]
    assert reported == REPORTS, f"csrss's announcement: {reported} {context}"
    status, detail = f2kboot.Expectation(expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"csrss's boot: {detail} {context}"
    assert stopped == "done", context
