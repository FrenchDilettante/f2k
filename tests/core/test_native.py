"""native - the kernel's own start of a native program (subsystem 1, ntdll alone), and the
processes and threads a native program makes (RtlCreateUserProcess, RtlCreateUserThread).

The minimal fixture boot: the kernel starts the one program itself, its standard handles
`redirected`, no smss and no csrss. The program is F2K's own nativehello.exe
(tests/core/nativehello), added to \\WINNT\\system32 of a copy of the disk. As Windows 2000 starts
smss.exe, its main thread starts at the image's entry point, NtProcessStartup, with the PEB as its
argument, after ntdll's LdrInitializeThunk (no kernel32 thunk: the image imports ntdll alone, and
ntdll's process start loads nothing else). A native program has no console: it reports on the
debugger's channel (DbgPrint, the debug port's `F2K: debug:` lines, as smss's own reports are), and
ends with NtTerminateProcess and a known status.

The second program, nativeparent.exe (tests/core/nativeparent, on the native runtime
userland/native), makes a thread of its own with RtlCreateUserThread and a native child (its own
image, its command line ending in ` child`) with RtlCreateUserProcess, as smss makes csrss: each
created suspended, resumed, waited for, its exit status read.

    uv run pytest tests/core/test_native.py
"""
from __future__ import annotations

import pytest

import f2kboot

NATIVEHELLO = f2kboot.BUILT_PROGRAMS / "nativehello.exe"
NATIVEPARENT = f2kboot.BUILT_PROGRAMS / "nativeparent.exe"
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


PARENT_COMMAND_LINE = r"WINNT\system32\nativeparent.exe"
# What the parent and its child report, in order: the thread's start and end, then the child's
# creation (suspended, a native image), the child's own reports (its command line, its image path:
# the NT path the parent gave, and the environment the parent's parameters carried), its end.
PARENT_REPORTS = [
    "nativeparent: thread suspend count before resume: 1",
    "nativeparent: thread saw its parameter: yes",
    "nativeparent: thread exit status: 0x2c",
    "nativeparent: child image subsystem native: yes",
    "nativeparent: child client id given: yes",
    "nativeparent: child suspend count before resume: 1",
    "nativeparent child: command line: nativeparent.exe child",
    r"nativeparent child: image path: \??\C:\WINNT\system32\nativeparent.exe",
    r"nativeparent child: SystemRoot: C:\WINNT",
    "nativeparent: child exit status: 0x2b",
]
# The parent's and the child's statuses (src/main.rs's PARENT_STATUS and CHILD_STATUS).
PARENT_STATUS = 0x2A
CHILD_STATUS = 0x2B


@pytest.mark.kernel
def test_a_native_program_creates_a_native_process_and_thread(builder, log_path, boot_timeout):
    """nativeparent's and its child's reports, in order; the child's end with its status, then
    the parent's, and the teardown audit."""
    build = builder([])
    assert NATIVEPARENT.exists(), f"{NATIVEPARENT} is missing: `make userland` builds and copies it"
    log, stopped = f2kboot.boot_with_programs(
        build, [NATIVEPARENT], log_path,
        cmdline=PARENT_COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.teardown_audited,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    lines = f2kboot.lines_of(log)
    reported = [line.split("debug: ", 1)[1] for line in lines if "debug: nativeparent" in line]
    assert reported == PARENT_REPORTS, f"nativeparent's reports: {reported} {context}"
    children = [line for line in lines if f2kboot.CHILD_END.match(line)]
    assert len(children) == 1, f"one child end line: {children} {context}"
    assert "(nativeparent) exited normally" in children[0], f"{children[0]} {context}"
    code = f2kboot.EXIT_CODE.search(children[0])
    assert code is not None and int(code.group(1)) == CHILD_STATUS, f"{children[0]} {context}"
    ended = [line for line in lines if f2kboot.END.match(line)]
    assert len(ended) == 1, f"one end line: {ended} {context}"
    assert "exited normally" in ended[0], f"{ended[0]} {context}"
    code = f2kboot.EXIT_CODE.search(ended[0])
    assert code is not None and int(code.group(1)) == PARENT_STATUS, f"{ended[0]} {context}"
    status, detail = f2kboot.Expectation(expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"nativeparent's boot: {detail} {context}"
    assert f2kboot.teardown_audited(log), f"no teardown audit {context}"
