"""lpc - LPC's port object, its datagrams and its connections (the LPC plan's slices L2 and L3),
from a native program.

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

Then connections, the program running itself again as the client (`lpccheck.exe --client`, its
reports `lpckid:`): a connect to a missing name; a request (NtListenPort: Type 10, the information as
its data, the client's CLIENT_ID) accepted with a wrong MessageId (STATUS_REPLY_MESSAGE_MISMATCH),
with a ClientId naming no thread (STATUS_INVALID_CID), then refused with information of its own,
which the client gets back with STATUS_PORT_CONNECTION_REFUSED; a secure connect requiring
S-1-5-18, which the administrator's server is not (STATUS_SERVER_SID_MISMATCH, never queued: the
server's next request is the next connect's); a secure connect requiring the server's own user,
accepted with a PortContext and information cut at what the client offered, completed (refused on
the connection port, and a second time); a datagram each way on the connected pair, the client's
carrying the PortContext.

The values not captured on Windows 2000 yet are the LPC fixture's to pin (tests/kernel32/lpc, the
plan's slice F): the refused Type's status, the waitable port's waits, the query's answer, the
second completion's status, the SID check's timing (book question 8).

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
    "lpccheck: connect missing: 0xc0000034",
    "lpccheck: request 1: type 10 lengths 5/29 cid client id nonzero view 0 data same",
    "lpccheck: accept wrong id: 0xc000021f",
    "lpccheck: accept no thread: 0xc000000b",
    "lpccheck: refuse: 0x0",
    "lpccheck: request 2: type 10 lengths 16/40 cid client data same",
    "lpccheck: accept: 0x0",
    "lpccheck: complete connection port: 0xc0000042",
    "lpccheck: complete: 0x0",
    "lpccheck: complete again: 0xc000000d",
    "lpccheck: from the client: type 3 cid client context 0x1234 data same",
    "lpccheck: client ended: yes status 0x2a",
]
# What the client (the program again, `lpccheck.exe --client`) reports, in order.
CLIENT_REPORTS = [
    "lpckid: refused: 0xc0000041 port no info 5 same",
    "lpckid: secure SYSTEM: 0xc00002a0",
    "lpckid: secure own user: 0x0 port yes max message 0x148 info 7 same",
    "lpckid: from the server: type 3 cid server context 0x0 data same",
]
# The program's status (src/main.rs's STATUS).
EXIT_STATUS = 0x2A
TIMEOUT = 20.0
FORBIDS = ["KERNEL PANIC", "F2K: object audit FAILED", "CPU EXCEPTION", "ended by fault"]


@pytest.mark.kernel
def test_a_native_program_sends_datagrams_and_connects_over_ports(builder, log_path, boot_timeout):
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
    reported = [line.split("debug: ", 1)[1] for line in lines if "debug: lpckid:" in line]
    assert reported == CLIENT_REPORTS, f"the client's reports: {reported} {context}"
    ended = [line for line in lines if f2kboot.END.match(line)]
    assert len(ended) == 1, f"one end line: {ended} {context}"
    assert "exited normally" in ended[0], f"{ended[0]} {context}"
    code = f2kboot.EXIT_CODE.search(ended[0])
    assert code is not None and int(code.group(1)) == EXIT_STATUS, f"{ended[0]} {context}"
    status, detail = f2kboot.Expectation(expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"lpccheck's boot: {detail} {context}"
    assert f2kboot.teardown_audited(log), f"no teardown audit {context}"
