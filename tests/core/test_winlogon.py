"""winlogon - the logon subsystem's boot chain, pinned end to end in one boot: smss starts
winlogon.exe as the session's Debug subsystem, winlogon loads the GINA the Winlogon key names
(the default msgina.dll), negotiates and initializes it, and makes its one logon attempt, which
the stub answers with the auto-logon; the Initial Command arrives on winlogon's LPC port, the
session's logon token is applied to winlogon's own process and read back (its user, its groups,
its logon session's id), the Initial Command's shell is started in session 0 and its token read
back through the shell's own process handle, the shell runs and reports on the debugger's
channel, and a Ctrl+Alt+Del chord injected through QEMU's keyboard is routed to the GINA's
WlxLoggedOnSAS, which the stub answers with NONE.

The boot is the `smss` one (tests/core/test_smssboot.py's): the kernel starts smss.exe, which
starts csrss.exe and winlogon.exe and sends the Initial Command through the started session. The
disk is a copy of the built one with the shell stand-in copied in as \\WINNT\\system32\\userinit.exe
(the Initial Command the seed carries, expanded): nativehello.exe, the native test program that
reports on the debugger's channel and ends with 0x2A — a Win32 program started through the shell
hand-off cannot write to the console yet, so the stand-in's report is the debug channel's. The
keyboard subsystem is declared (the chord arrives through it), and the chord is pressed once,
through QMP, when the Initial Command's receipt shows on COM1.

Every expected string is a named constant below, matched as a whole line against the captured
log: a plain string is an exact line, a compiled pattern a shape with the machine's own values
(process ids, the token's id, the account domain's sub-authorities) masked, as
tests/core/test_smssboot.py masks them. The chain's lines are asserted in their causal order —
each step's report is made by the same thread that made the step before it, or synchronously
inside it — so a regression fails on the first step that breaks, with the expected shapes printed
against the lines actually captured.

    uv run pytest tests/core/test_winlogon.py
"""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

import pytest

import f2kboot

SMSS = f2kboot.BUILT_PROGRAMS / "smss.exe"
# The shell stand-in: a native image that reports on the debugger's channel and ends with 0x2A,
# copied in as the Initial Command's image.
NATIVEHELLO = f2kboot.BUILT_PROGRAMS / "nativehello.exe"
USERINIT_ON_DISK = f"{f2kboot.SYSTEM_DIRECTORY}userinit.exe"
OPTION = "smss"
# The subsystems the boot declares: the keyboard, the chord the SAS arrives through.
NEEDS = ["keyboard"]
# The Initial Command the seed carries (the Session Manager key's stand-in value), expanded
# through smss's environment (%SystemRoot% = C:\\WINNT); winlogon starts its first word as the
# shell's image.
INITIAL_COMMAND = r"C:\WINNT\System32\userinit.exe"

# --- The expected strings, as whole-line rules (a string: that exact line; a pattern: a shape) --

# smss's reports of the chain's first step, in order within its own reports: winlogon started as
# the Debug subsystem and registered, the Initial Command sent through the started session (not
# run as a direct child), and the wait smss's start ends in.
SMSS_REPORTS = [
    r"smss: subsystem Debug: \??\C:\WINNT\System32\winlogon.exe started",
    "smss: subsystem Debug: registered",
    rf"smss: Initial Command: {INITIAL_COMMAND} sent to the session",
    "smss: subsystem Windows: waiting",
]

# winlogon's startup reports, in order: its command line, then the GINA stub loaded from the
# Winlogon key's default, the version negotiation (dispatch version 1.3, accepted), the
# initialization, and the one logon attempt the stub answers with the auto-logon.
WINLOGON_STARTUP = [
    r"winlogon: command line: C:\WINNT\System32\winlogon.exe",
    "winlogon: GINA loaded: msgina.dll",
    "winlogon: GINA WlxNegotiate: level 0x00010003, accepted",
    "winlogon: GINA WlxInitialize: done",
    "winlogon: GINA WlxLoggedOutSAS: LOGON (1): auto-logon",
]

# The logon chain once the Initial Command arrives on winlogon's port, in causal order: the
# command received; the kernel recording the logon the token application makes (the logon
# session's id is the interactive logon's fixed id; the token's id and the process it is given
# to are the machine's own, masked); the token applied and read back — its user (the account
# domain's sub-authorities masked, as tests/core/test_smssboot.py masks them), its groups' count
# and its logon session's id; the shell started (its process id masked) and its token read back
# through the shell's own process handle; the shell's own reports on the debugger's channel; and
# its end (the stand-in's exit status, 0x2A).
LOGON_CHAIN = [
    f"winlogon: Initial Command received: {INITIAL_COMMAND}",
    re.compile(r"F2K: logon session 0x0000c1a5: token 0x[0-9a-f]{8} given to process \d+"
               r" \(logon recorded\)"),
    "winlogon: logon token applied (0x00000000)",
    re.compile(r"winlogon: token user: S-1-5-21-\d+-\d+-\d+-1000"),
    "winlogon: token groups: 8",
    "winlogon: token logon id: 0x0000c1a5",
    re.compile(rf"winlogon: shell started: {re.escape(INITIAL_COMMAND)} \(process \d+\)"),
    re.compile(r"winlogon: shell token user: S-1-5-21-\d+-\d+-\d+-1000"),
    "winlogon: shell token logon id: 0x0000c1a5",
    "nativehello: entry argument is the PEB: yes",
    "nativehello: PEB ImageSubsystem: 1",
    "nativehello: kernel32 loaded: no",
    re.compile(r"F2K: child process \d+ \(userinit\) exited normally \(exit code=42\)"),
]

# The SAS the boot injects, routed to the GINA: the chord received on the port as the
# Ctrl+Alt+Del SAS, and the logged-on SAS the stub answers with NONE (stay logged on). These
# lines are kept out of the chain above: when they land between its steps is the injecting
# host's timing, not the chain's order.
SAS_REPORTS = [
    "winlogon: SAS received: CTRL_ALT_DEL (1)",
    "winlogon: GINA WlxLoggedOnSAS: NONE (2)",
]

# How long the boot may take on the wall clock, and the lines no boot of the chain may show.
TIMEOUT = 30.0
FORBIDS = ["KERNEL PANIC", "CPU EXCEPTION", "STOP: ", "F2K: process 1 of"]
# The chord, as QMP qcodes: Ctrl+Alt+Del.
SAS_CHORD = "ctrl-alt-delete"
# The debug channel's prefix on a raw COM1 line.
DEBUG_PREFIX = "F2K: debug: "


def whole(expected: str | re.Pattern[str], line: str) -> bool:
    """Whether a captured line satisfies an expected rule: equal to a string, or a pattern's
    whole match (f2kboot.matches_whole's rule)."""
    if isinstance(expected, str):
        return line == expected
    return expected.fullmatch(line) is not None


def disk_with_shell(build: f2kboot.Build, path: Path) -> Path:
    """A copy of `build`'s disk at `path` with the shell stand-in copied in as the Initial
    Command's image, \\WINNT\\system32\\userinit.exe."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(build.disk.read_bytes())
    subprocess.run(
        ["mcopy", "-o", "-i", f"{path}{f2kboot.PARTITION}", str(NATIVEHELLO), USERINIT_ON_DISK],
        check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    return path


def normalized(line: str) -> str:
    """A raw COM1 line as the rules name it: the debug channel's prefix dropped."""
    return line[len(DEBUG_PREFIX):] if line.startswith(DEBUG_PREFIX) else line


def debug_lines(log: str, program: str) -> list[str]:
    """`program`'s lines on the debugger's channel, prefixes dropped."""
    return [normalized(line) for line in f2kboot.lines_of(log)
            if line.startswith(f"{DEBUG_PREFIX}{program}:")]


def chain_lines(log: str) -> list[str]:
    """The chain's lines in the log's order, prefixes dropped: winlogon's and the shell
    stand-in's reports, the kernel's logon record and the shell's end — the SAS pair left out
    (its place among them is the injecting host's timing)."""
    kept = []
    for line in f2kboot.lines_of(log):
        line = normalized(line)
        if "SAS received" in line or "WlxLoggedOnSAS" in line:
            continue
        if (line.startswith(("winlogon:", "nativehello:", "F2K: logon session"))
                or re.match(r"F2K: child process \d+ \(userinit\) ", line)):
            kept.append(line)
    return kept


def shown(expected: list[str | re.Pattern[str]], actual: list[str]) -> str:
    """The expected rules against the lines captured, pair by pair, the mismatches marked — what
    a failure message prints so a regression is diagnosable from the pytest output alone."""
    rows = []
    for index in range(max(len(expected), len(actual))):
        want = expected[index] if index < len(expected) else "(none)"
        got = actual[index] if index < len(actual) else "(none)"
        matched = (index < len(expected) and index < len(actual)
                   and whole(want, got))
        mark = "  " if matched else "!!"
        shown_want = want.pattern if isinstance(want, re.Pattern) else want
        rows.append(f"{mark} expected: {shown_want}\n{mark} captured: {got}")
    return "\n".join(rows)


def in_order(lines: list[str], expected: list[str | re.Pattern[str]]) -> bool:
    """Whether the lines run the expected rules as a subsequence, in order."""
    at = 0
    for line in lines:
        if at < len(expected) and whole(expected[at], line):
            at += 1
    return at == len(expected)


@pytest.mark.kernel
def test_the_logon_chain_from_smss_to_the_shell(builder, log_path, boot_timeout):
    """One boot, the whole chain: smss starts winlogon, the GINA stub loads and auto-logs-on,
    the token is applied, the shell starts and runs, and an injected SAS reaches the GINA."""
    for program in (SMSS, NATIVEHELLO):
        assert program.exists(), f"{program} is missing: `make userland` builds and copies it"
    build = builder([])
    variant = disk_with_shell(build, f2kboot.WORK / "variants" / f"{log_path.stem}.img")
    injected = False

    def during(socket: Path, log: str) -> None:
        # The chord once, when the Initial Command's receipt shows the port is served and the
        # logon state is the logged-on one the GINA's answer set.
        nonlocal injected
        if not injected and "winlogon: Initial Command received" in log:
            f2kboot.press(socket, [SAS_CHORD])
            injected = True

    def done(log: str) -> bool:
        return ("STOP: " in log
                or ("WlxLoggedOnSAS" in log and "exit code=42" in log))

    try:
        log, stopped = f2kboot.boot(
            f2kboot.Build(build.kernel, variant), image="kernel", memory=f2kboot.RAM_MEMORY,
            log_path=log_path, kernel_options=OPTION, needs=NEEDS, done=done, during=during,
            timeout=boot_timeout(TIMEOUT),
        )
    finally:
        variant.unlink(missing_ok=True)
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"

    # smss's part: winlogon started as the Debug subsystem, the Initial Command sent through the
    # session, and the wait the start ends in.
    smss_lines = debug_lines(log, "smss")
    wanted = "\n".join(SMSS_REPORTS)
    captured = "\n".join(smss_lines)
    assert in_order(smss_lines, SMSS_REPORTS), (
        f"smss's reports did not run the chain's first step in order; expected, in order:\n"
        f"{wanted}\ncaptured:\n{captured}\n{context}")

    # The chain itself, in causal order, from one boot's single captured log.
    chain = chain_lines(log)
    expected = [*WINLOGON_STARTUP, *LOGON_CHAIN]
    assert len(chain) == len(expected) and all(
        whole(rule, line) for rule, line in zip(expected, chain)
    ), f"the chain's lines:\n{shown(expected, chain)}\n{context}"

    # The SAS: the injected chord routed to the GINA's logged-on SAS, answered NONE.
    sas = [line for line in debug_lines(log, "winlogon")
           if "SAS received" in line or "WlxLoggedOnSAS" in line]
    assert len(sas) == len(SAS_REPORTS) and all(
        whole(rule, line) for rule, line in zip(SAS_REPORTS, sas)
    ), f"the SAS pair:\n{shown(SAS_REPORTS, sas)}\n{context}"

    # The boot itself: its own checks passed, and none of the stop lines showed.
    status, detail = f2kboot.Expectation(
        expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"the boot: {detail} {context}"
    assert stopped == "done", context
