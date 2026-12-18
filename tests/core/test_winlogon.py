"""winlogon - the logon subsystem's boot chain, pinned end to end in one boot: smss starts
winlogon.exe as the session's Debug subsystem, winlogon loads the GINA the Winlogon key names
(the default msgina.dll), negotiates and initializes it, and makes its one logon attempt, which
the stub answers with the auto-logon; the Initial Command arrives on winlogon's LPC port, the
session's logon token is applied to winlogon's own process and read back (its user, its groups,
its logon session's id), the Initial Command's shell is started in session 0 and its token read
back through the shell's own process handle, the shell — a Win32 console program — writes to the
console through the hand-off and ends with 0, and a Ctrl+Alt+Del chord injected through QEMU's
keyboard is routed to the GINA's WlxLoggedOnSAS, which the stub answers with NONE.

The boot is the `smss` one (tests/core/test_smssboot.py's): the kernel starts smss.exe, which
starts csrss.exe and winlogon.exe and sends the Initial Command through the started session. The
disk is a copy of the built one with the shell stand-in copied in as \\WINNT\\system32\\cmd.exe
(the Initial Command the seed carries, expanded): pwd.exe, the Win32 console program that prints
the current directory and ends with 0. Through the hand-off it writes to the console the chain
shares — its line on COM1 as raw console bytes — which is the regression this test pins: started
through the shell hand-off, a Win32 console program used to exit 1 silently, its process
parameters carrying no standard handles. The keyboard subsystem is declared (the chord arrives
through it), and the chord is pressed once, through QMP, when the Initial Command's receipt shows
on COM1.

A second boot pins the default image's boot order: the cmd disk `make cmd-disk` makes — the disk
`make run` and `make vbox-image` boot — carries a Limine entry whose command line is `smss` before
the `--` and F2K's cmd.exe after it; booted through Limine by that entry, the boot runs the whole
chain and lands at a usable cmd: the chain's reports on COM1, then cmd's banner, and the prompt on
the screen, which reads a line from the keyboard.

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

import fcntl
import re
import subprocess
from pathlib import Path

import pytest

import f2kboot

SMSS = f2kboot.BUILT_PROGRAMS / "smss.exe"
# The shell stand-in: pwd.exe, a Win32 console program that prints the current directory and ends
# with 0, copied in as the Initial Command's image.
PWD = f2kboot.BUILT_PROGRAMS / "pwd.exe"
SHELL_ON_DISK = f"{f2kboot.SYSTEM_DIRECTORY}cmd.exe"
OPTION = "smss"
# The subsystems the boot declares: the keyboard, the chord the SAS arrives through.
NEEDS = ["keyboard"]
# The Initial Command the seed carries (the Session Manager key's stand-in value), expanded
# through smss's environment (%SystemRoot% = C:\\WINNT); winlogon starts its first word as the
# shell's image.
INITIAL_COMMAND = r"C:\WINNT\System32\cmd.exe"
# The line the shell stand-in prints on the console: the current directory the chain hands down
# (smss's own, the system directory), as raw console bytes on COM1 — no debug prefix.
SHELL_OUTPUT = r"C:\WINNT\system32"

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
# through the shell's own process handle; the shell's own output on the console (raw bytes, no
# debug prefix); and its end (exit code 0).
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
    SHELL_OUTPUT,
    re.compile(r"F2K: child process \d+ \(cmd\) exited normally \(exit code=0\)"),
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
    Command's image, \\WINNT\\system32\\cmd.exe."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(build.disk.read_bytes())
    subprocess.run(
        ["mcopy", "-o", "-i", f"{path}{f2kboot.PARTITION}", str(PWD), SHELL_ON_DISK],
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
    """The chain's lines in the log's order, prefixes dropped: winlogon's reports, the kernel's
    logon record, the shell's console output and its end — the SAS pair left out (its place among
    them is the injecting host's timing)."""
    kept = []
    for line in f2kboot.lines_of(log):
        line = normalized(line)
        if "SAS received" in line or "WlxLoggedOnSAS" in line:
            continue
        if (line.startswith(("winlogon:", "F2K: logon session"))
                or line == SHELL_OUTPUT
                or re.match(r"F2K: child process \d+ \(cmd\) ", line)):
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
    the token is applied, the shell starts, writes to the console through the hand-off and ends
    with 0, and an injected SAS reaches the GINA."""
    for program in (SMSS, PWD):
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
                or ("WlxLoggedOnSAS" in log and "exit code=0" in log))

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


# --- The default image's boot order -------------------------------------------------------------

# The cmd disk `make cmd-disk` makes — the disk `make run` and `make vbox-image` boot.
CMD_DISK = f2kboot.BUILT / "f2k-cmd-disk.img"
# The command line its Limine entry carries: the option `smss` before the `--` (the session stack
# instead of the command line's programs), F2K's cmd.exe after it (the Makefile's CMDLINE).
DEFAULT_ENTRY = r"smss -- WINNT\system32\cmd.exe"
# cmd's banner and prompt, as console output: raw bytes on COM1, and rows on the screen.
BANNER = "F2K [Version 5.00.2195]"
PROMPT = r"C:\WINNT\system32>"

# The chain the default image's boot runs, as whole-line rules in causal order, in two groups:
# smss's own reports (its configuration's lines between them left out), and winlogon's with the
# shell's — the two processes run concurrently, so their lines interleave and each group is
# asserted in order within itself. Then cmd's banner as console output (raw bytes, no prefix).
DEFAULT_SMSS = [
    r"smss: subsystem Windows: \??\C:\WINNT\System32\csrss.exe started",
    "smss: subsystem Windows: registered",
    r"smss: subsystem Debug: \??\C:\WINNT\System32\winlogon.exe started",
    "smss: subsystem Debug: registered",
    f"smss: Initial Command: {INITIAL_COMMAND} sent to the session",
    "smss: subsystem Windows: waiting",
]
DEFAULT_SHELL = [
    *WINLOGON_STARTUP,
    f"winlogon: Initial Command received: {INITIAL_COMMAND}",
    re.compile(r"F2K: logon session 0x0000c1a5: token 0x[0-9a-f]{8} given to process \d+"
               r" \(logon recorded\)"),
    "winlogon: logon token applied (0x00000000)",
    re.compile(rf"winlogon: shell started: {re.escape(INITIAL_COMMAND)} \(process \d+\)"),
    BANNER,
]


def rows_of(screen: f2kboot.TextScreen) -> list[str]:
    """The text screen's rows, their trailing blanks dropped."""
    return [screen.text(row).rstrip(" \0") for row in range(f2kboot.ROWS)]


@pytest.mark.kernel
def test_the_default_cmd_disk_boots_to_a_usable_cmd(builder, log_path, boot_timeout, request):
    """The default image — the cmd disk `make cmd-disk` makes, the one `make run` and
    `make vbox-image` boot — boots through the session stack and lands at a usable cmd. Its
    Limine entry's command line, read back off the volume, is pinned; booted through Limine by
    that entry, the boot runs kernel → smss → csrss → winlogon → auto-logon → token → hand-off,
    and cmd — the Initial Command's shell — prints its banner and prompt and reads a line from
    the keyboard (Return is typed at the prompt; a fresh prompt below it ends the boot)."""
    if request.config.getoption("--no-build"):
        pytest.skip("--no-build: this test makes the cmd disk itself")
    build = builder([])
    # The cmd disk the Makefile's cmd-disk target makes, without rebuilding the disk under the
    # other workers' boots: `-o disk` leaves the disk as the run's build left it, and the build
    # lock keeps this make clear of another worker's build. Only the cmd disk image is written.
    with open(f2kboot.WORK / "build.lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        subprocess.run(
            ["make", "-o", "disk", "cmd-disk", "CARGO_FEATURES=",
             f"KERNEL_PROFILE={f2kboot.PROFILE}", "DEBUGPORT=1", "TEST_HOOKS=1"],
            check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    # The entry's command line, read back off the cmd disk's volume: the Makefile's recipe,
    # pinned, and the boot below is driven by it.
    conf = f2kboot.WORK / "variants" / f"{log_path.stem}.conf"
    conf.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        ["mcopy", "-o", "-i", f"{CMD_DISK}{f2kboot.PARTITION}",
         "::/boot/limine/limine.conf", str(conf)],
        check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    entry = conf.read_text()
    conf.unlink()
    line = next((line for line in entry.splitlines()
                 if line.strip().startswith("cmdline:")), None)
    assert line == f"    cmdline: {DEFAULT_ENTRY}", (
        f"the cmd disk's Limine entry carries {line!r}, expected"
        f" '    cmdline: {DEFAULT_ENTRY}'\n{entry}")
    options, separator, command = line.strip()[len("cmdline:"):].strip().partition(" -- ")
    assert separator, f"no `--` in the entry's command line: {line!r}"

    # The boot the entry describes, through Limine. Return is typed at the prompt once it shows
    # on the screen; the boot ends when a fresh prompt shows below it — the line was read from
    # the keyboard and run — and the screen is kept.
    pressed_at: int | None = None
    screen: f2kboot.TextScreen | None = None

    def during(socket: Path, log: str) -> None:
        nonlocal pressed_at, screen
        if screen is not None:
            return
        current = f2kboot.read_text_screen(socket)
        rows = rows_of(current)
        last = next((row for row in reversed(range(len(rows))) if rows[row]), None)
        if last is None:
            return
        if pressed_at is not None:
            if last > pressed_at and rows[last] == PROMPT:
                screen = current
            return
        if rows[last] == PROMPT:
            pressed_at = last
            f2kboot.press(socket, ["ret"])

    def done(log: str) -> bool:
        return screen is not None or "STOP: " in log

    log, stopped = f2kboot.boot(
        f2kboot.Build(build.kernel, CMD_DISK), image="disk", memory=f2kboot.RAM_MEMORY,
        log_path=log_path, kernel_options=options.strip(), cmdline=command.strip(),
        needs=f2kboot.command_needs(command.strip(), "keyboard"),
        done=done, during=during, timeout=boot_timeout(TIMEOUT))
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"

    # The chain, in causal order, from the one boot's captured log: smss's reports within
    # themselves, then winlogon's and the shell's within themselves (the two processes run
    # concurrently, so their lines interleave), and cmd's banner as raw console bytes.
    smss_lines = [line for line in debug_lines(log, "smss")
                  if line.startswith(("smss: subsystem", "smss: Initial Command"))]
    shell_lines = []
    for line in f2kboot.lines_of(log):
        line = normalized(line)
        if (line.startswith(("winlogon:", "F2K: logon session")) or line == BANNER):
            shell_lines.append(line)
    for name, lines, expected in (("smss", smss_lines, DEFAULT_SMSS),
                                  ("winlogon and the shell", shell_lines, DEFAULT_SHELL)):
        wanted = "\n".join(rule.pattern if isinstance(rule, re.Pattern) else rule
                           for rule in expected)
        captured = "\n".join(lines)
        assert in_order(lines, expected), (
            f"the default image's boot did not run {name}'s part of the chain in order;"
            f" expected, in order:\n{wanted}\ncaptured:\n{captured}\n{context}")

    # The usable cmd: the prompt showed on the screen, Return was read from the keyboard, and a
    # fresh prompt showed below it.
    assert screen is not None, f"no prompt on the screen, or no answer to Return {context}"
    rows = rows_of(screen)
    shown_rows = "\n".join(rows)
    assert BANNER in rows and PROMPT in rows, (
        f"the screen does not show cmd's banner and prompt:\n{shown_rows}\n{context}")
    assert stopped == "done", context
    status, detail = f2kboot.Expectation(
        expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"the boot: {detail} {context}"
