"""lpc - LPC's port object and its datagrams (the LPC plan's slice L2), from a native program.

The minimal fixture boot, as test_native.py's: the kernel starts lpccheck.exe (tests/core/lpccheck,
on the native runtime userland/native) itself, no smss and no csrss. Its two threads create ports
(NtCreatePort, NtCreateWaitablePort) and send datagrams (NtRequestPort) that they receive
(NtReplyWaitReceivePortEx), reporting on the debugger's channel each call's status and the received
headers as numbers and relations (`cid self`, `id above`), never an address: the creates' refusals
(MaxConnectionInfoLength and MaxMessageLength past 256, a name taken), the queue's order and
stamps (Type 3, the lengths the sender gave, the sender's CLIENT_ID, ids nonzero and rising, no
view size, no PortContext), the headers a send refuses (TotalLength past 0x148, a Type, DataLength
past TotalLength), a receiver blocked until a datagram comes, an unnamed port sending to itself,
NtQueryInformationPort, and a waitable port's handle signaled while its queue holds a message.

The values not captured on Windows 2000 yet are the LPC fixture's to pin (tests/kernel32/lpc, the
plan's slice F): the refused Type's status, the waitable port's waits, the query's answer.

    uv run pytest tests/core/test_lpc.py
"""
from __future__ import annotations

import pytest

import f2kboot

LPCCHECK = f2kboot.BUILT_PROGRAMS / "lpccheck.exe"
COMMAND_LINE = r"WINNT\system32\lpccheck.exe"
# What the program reports, in order.
REPORTS = [
    "lpccheck: create named: 0x0",
    "lpccheck: create MaxConnectionInfoLength 257: 0xc00000f1",
    "lpccheck: create MaxMessageLength 257: 0xc00000f2",
    "lpccheck: create again: 0xc0000035",
    "lpccheck: empty receive: 0x102",
    "lpccheck: datagram 1: type 3 lengths 3/27 cid self id nonzero view 0 context 0 data same",
    "lpccheck: datagram 2: type 3 lengths 3/27 cid self id above view 0 context 0 data same",
    "lpccheck: too long: 0xc000002f",
    "lpccheck: typed: 0xc000000d",
    "lpccheck: short total: 0xc000000d",
    "lpccheck: blocked receiver: ended yes type 3 cid sender data same",
    "lpccheck: create unnamed: 0x0",
    "lpccheck: unconnected: type 3 data same",
    "lpccheck: query: 0x0 length 0",
    "lpccheck: create waitable: 0x0",
    "lpccheck: waitable: empty 0x102 queued 0x0 drained 0x102 type 3",
]
# The program's status (src/main.rs's STATUS).
EXIT_STATUS = 0x2A
TIMEOUT = 20.0
FORBIDS = ["KERNEL PANIC", "F2K: object audit FAILED", "CPU EXCEPTION", "ended by fault"]


@pytest.mark.kernel
def test_a_native_program_sends_and_receives_datagrams_over_ports(builder, log_path, boot_timeout):
    """lpccheck's reports on the debugger's channel, in order, then its end with its status and
    the teardown audit (every port and message gone with the process)."""
    build = builder([])
    assert LPCCHECK.exists(), f"{LPCCHECK} is missing: `make userland` builds and copies it"
    log, stopped = f2kboot.boot_with_programs(
        build, [LPCCHECK], log_path,
        cmdline=COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.teardown_audited,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    lines = f2kboot.lines_of(log)
    reported = [line.split("debug: ", 1)[1] for line in lines if "debug: lpccheck:" in line]
    assert reported == REPORTS, f"lpccheck's reports: {reported} {context}"
    ended = [line for line in lines if f2kboot.END.match(line)]
    assert len(ended) == 1, f"one end line: {ended} {context}"
    assert "exited normally" in ended[0], f"{ended[0]} {context}"
    code = f2kboot.EXIT_CODE.search(ended[0])
    assert code is not None and int(code.group(1)) == EXIT_STATUS, f"{ended[0]} {context}"
    status, detail = f2kboot.Expectation(expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"lpccheck's boot: {detail} {context}"
    assert f2kboot.teardown_audited(log), f"no teardown audit {context}"
