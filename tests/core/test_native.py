"""native - the kernel's own start of a native program (subsystem 1, ntdll alone).

The minimal fixture boot: the kernel starts the one program itself, its standard handles
`redirected`, no smss and no csrss. The program is F2K's own nativehello.exe
(tests/core/nativehello), added to \\WINNT\\system32 of a copy of the disk. As Windows 2000 starts
smss.exe, its main thread starts at the image's entry point, NtProcessStartup, with the PEB as its
argument, after ntdll's LdrInitializeThunk (no kernel32 thunk: the image imports ntdll alone, and
ntdll's process start loads nothing else). A native program has no console: it reports on the
debugger's channel (DbgPrint, the debug port's `F2K: debug:` lines, as smss's own reports are), and
ends with NtTerminateProcess and a known status.

    uv run pytest tests/core/test_native.py
"""
from __future__ import annotations

import pytest

import f2kboot

NATIVEHELLO = f2kboot.BUILT_PROGRAMS / "nativehello.exe"
COMMAND_LINE = r"WINNT\system32\nativehello.exe"
# What the program reports, in order: its argument is the PEB, the PEB names a native image, and
# kernel32 is not loaded.
REPORTS = [
    "nativehello: entry argument is the PEB: yes",
    "nativehello: PEB ImageSubsystem: 1",
    "nativehello: kernel32 loaded: no",
]
# NtTerminateProcess's status (src/main.rs's EXIT_STATUS).
EXIT_STATUS = 0x2A
TIMEOUT = 20.0
FORBIDS = ["KERNEL PANIC", "F2K: object audit FAILED", "CPU EXCEPTION", "ended by fault"]


@pytest.mark.kernel
def test_a_native_program_starts_at_its_entry_with_the_peb(builder, log_path, boot_timeout):
    """nativehello's reports on the debugger's channel, in order, then its end with its status
    and the teardown audit."""
    build = builder([])
    assert NATIVEHELLO.exists(), f"{NATIVEHELLO} is missing: `make userland` builds and copies it"
    log, stopped = f2kboot.boot_with_programs(
        build, [NATIVEHELLO], log_path,
        cmdline=COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.teardown_audited,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    lines = f2kboot.lines_of(log)
    reported = [line.split("debug: ", 1)[1] for line in lines if "debug: nativehello:" in line]
    assert reported == REPORTS, f"nativehello's reports: {reported} {context}"
    ended = [line for line in lines if f2kboot.END.match(line)]
    assert len(ended) == 1, f"one end line: {ended} {context}"
    assert "exited normally" in ended[0], f"{ended[0]} {context}"
    code = f2kboot.EXIT_CODE.search(ended[0])
    assert code is not None and int(code.group(1)) == EXIT_STATUS, f"{ended[0]} {context}"
    status, detail = f2kboot.Expectation(expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"nativehello's boot: {detail} {context}"
    assert f2kboot.teardown_audited(log), f"no teardown audit {context}"
