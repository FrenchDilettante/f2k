"""mouse - the PS/2 mouse's path from the i8042's auxiliary port to the mouse class driver, driven
through QEMU's monitor: the packets the driver assembles, and the MOUSE_INPUT_DATA records it hands
the class.

The boot is hello's program smoke (as tests/core/test_input.py's: the kernel through QEMU's Multiboot
loader, `hello.exe` from the volume's root, a QMP socket beside it), with the `mouse-smoke`
test hook armed (the kernel option `testhook=mouse-smoke`): the mouse driver's DPC reports on COM1 each packet it assembles

    F2K: mouse: packet 28 0a fb 00          (byte 0, X, Y growing upward, the wheel's byte)

and the class driver each record it is handed

    F2K: mouse: record flags=0x0000 buttons=0x0001 data=0 raw=0x1 x=10 y=5

(Y growing downward, the button flags' transitions, the wheel's delta). No window station runs, so
the class drops the records once reported. Once the program has ended and been torn down, the mouse
is moved, clicked and its wheel turned with QMP's `input-send-event` (`rel` axes, `btn` events)
while the idle thread keeps serving interrupts; each step waits, bounded, for its records.

What the emulator was found to do, and the cases pin: bring-up finds a wheel mouse (it answers the
IntelliMouse knock with ID 3, so its packets are 4 bytes); a `rel` move reaches the PS/2 mouse with
no display and no grab; a button's press and release are two packets; `wheel-up` turns the wheel
away from the user (the packet's Z byte 0xff: a delta of +120) and `wheel-down` toward (+1: -120),
the button's release sending a packet of its own that changes nothing (a record with no flags).

    uv run pytest tests/core/test_mouse.py
"""
from __future__ import annotations

import re
import time
from dataclasses import dataclass
from pathlib import Path

import pytest

import f2kboot

# The kernel option that arms the mouse diagnostic (kernel/src/boot/testhook.rs).
HOOK = "testhook=mouse-smoke"
# How long one step's records may take to arrive.
STEP_TIMEOUT = 5.0

READY = "F2K: mouse: mouse ready on IRQ 12 (wheel)"
PACKET = re.compile(r"^F2K: mouse: packet ((?:[0-9a-f]{2} ?){3,4})$")
RECORD = re.compile(
    r"^F2K: mouse: record flags=0x([0-9a-f]+) buttons=0x([0-9a-f]+) data=(-?\d+) raw=0x([0-9a-f]+)"
    r" x=(-?\d+) y=(-?\d+)$")

# MOUSE_INPUT_DATA's button flags.
LEFT_DOWN, LEFT_UP = 0x0001, 0x0002
RIGHT_DOWN, RIGHT_UP = 0x0004, 0x0008
MIDDLE_DOWN, MIDDLE_UP = 0x0010, 0x0020
WHEEL = 0x0400


@dataclass(frozen=True)
class Record:
    flags: int
    buttons: int
    data: int
    raw: int
    x: int
    y: int


@dataclass
class Step:
    """QMP input events sent together, and how many records they make."""

    events: list[dict]
    records_expected: int
    lines: list[str] | None = None

    @property
    def records(self) -> list[Record]:
        found = []
        for match in map(RECORD.match, self.lines or []):
            if match:
                flags, buttons, data, raw, x, y = match.groups()
                found.append(Record(int(flags, 16), int(buttons, 16), int(data), int(raw, 16),
                                    int(x), int(y)))
        return found

    @property
    def packets(self) -> list[list[int]]:
        return [[int(byte, 16) for byte in match.group(1).split()]
                for match in map(PACKET.match, self.lines or []) if match]


def rel(x: int = 0, y: int = 0) -> list[dict]:
    """A relative move's events."""
    return [{"type": "rel", "data": {"axis": axis, "value": value}}
            for axis, value in (("x", x), ("y", y)) if value]


def btn(button: str, down: bool) -> list[dict]:
    """A button's (or the wheel's) event."""
    return [{"type": "btn", "data": {"down": down, "button": button}}]


def send(events: list[dict]) -> dict:
    return {"execute": "input-send-event", "arguments": {"events": events}}


def mouse_lines(log_path: Path) -> list[str]:
    return [line.strip() for line in f2kboot.lines_of(f2kboot.read_log(log_path))
            if line.startswith("F2K: mouse: ")]


def run(builder, log_path: Path, boot_timeout, steps: list[Step]) -> list[str]:
    """Boot hello with the diagnostic, then run each step once the program has ended: its events
    (each list one input-send-event, sent in order in one QMP session), then a bounded wait for its
    records. Each step keeps the diagnostic's lines it produced; the boot's own mouse lines are
    returned."""
    ran: list[bool] = []

    def observe(socket: Path) -> None:
        for step in steps:
            before = len(mouse_lines(log_path))
            f2kboot.qmp_command(socket, [send(events) for events in step.events])
            deadline = time.monotonic() + STEP_TIMEOUT
            while (sum(1 for line in mouse_lines(log_path)[before:] if RECORD.match(line))
                   < step.records_expected and time.monotonic() < deadline):
                time.sleep(0.05)
            step.lines = mouse_lines(log_path)[before:]
        ran.append(True)

    log, stopped = f2kboot.boot(
        builder([]),
        image="kernel",
        kernel_options=HOOK,
        cmdline=f2kboot.HELLO.command,
        memory=f2kboot.RAM_MEMORY,
        log_path=log_path,
        timeout=boot_timeout(f2kboot.CORPUS_TIMEOUT) + STEP_TIMEOUT * len(steps),
        done=f2kboot.teardown_audited,
        observe=observe,
        needs=f2kboot.command_needs(f2kboot.HELLO.command, "keyboard"),
        mouse=True,
    )
    if not ran:
        pytest.fail(f"the boot never reached its teardown (stopped: {stopped})\n"
                    f"{f2kboot.failure_context(log_path, log)}", pytrace=False)
    mismatch = f2kboot.compare_block(f2kboot.HELLO, log, [])
    assert mismatch is None, f"the serial log does not carry hello's block: {mismatch}\nlog: {log_path}"
    boot_lines = [line for line in mouse_lines(log_path)
                  if not PACKET.match(line) and not RECORD.match(line)]
    assert READY in boot_lines, f"bring-up: {boot_lines}\nlog: {log_path}"
    for step in steps:
        assert step.lines is not None and len(step.records) == step.records_expected, (
            f"{step.events}: records: {step.lines}\nlog: {log_path}")
    return boot_lines


@pytest.mark.kernel
def test_the_driver_reports_moves_buttons_and_the_wheel(builder, log_path, boot_timeout):
    """Each QMP step's packets and records: moves sign-extended with Y flipped to grow downward,
    each button's press and release a transition of its own, the wheel's turns a delta of 120 a
    notch, and the packets 4 bytes (a wheel mouse)."""
    move = Step([rel(10, 5)], 1)
    back = Step([rel(-7, -3)], 1)
    left = Step([btn("left", True), btn("left", False)], 2)
    right = Step([btn("right", True), btn("right", False)], 2)
    middle = Step([btn("middle", True), btn("middle", False)], 2)
    drag = Step([btn("left", True), rel(4, 0), btn("left", False)], 3)
    up = Step([btn("wheel-up", True), btn("wheel-up", False)], 2)
    down = Step([btn("wheel-down", True), btn("wheel-down", False)], 2)
    steps = [move, back, left, right, middle, drag, up, down]
    run(builder, log_path, boot_timeout, steps)

    assert move.records == [Record(0, 0, 0, 0, 10, 5)], move.lines
    assert move.packets == [[0x28, 0x0A, 0xFB, 0x00]], move.lines
    assert back.records == [Record(0, 0, 0, 0, -7, -3)], back.lines
    assert back.packets == [[0x18, 0xF9, 0x03, 0x00]], back.lines

    assert [(r.buttons, r.raw) for r in left.records] == [(LEFT_DOWN, 1), (LEFT_UP, 0)], left.lines
    assert [(r.buttons, r.raw) for r in right.records] == [(RIGHT_DOWN, 2), (RIGHT_UP, 0)], right.lines
    assert [(r.buttons, r.raw) for r in middle.records] == [(MIDDLE_DOWN, 4), (MIDDLE_UP, 0)], middle.lines
    assert [(r.buttons, r.x) for r in drag.records] == [(LEFT_DOWN, 0), (0, 4), (LEFT_UP, 0)], drag.lines

    still = Record(0, 0, 0, 0, 0, 0)
    assert up.records == [Record(0, WHEEL, 120, 0, 0, 0), still], up.lines
    assert up.packets == [[0x08, 0x00, 0x00, 0xFF], [0x08, 0x00, 0x00, 0x00]], up.lines
    assert down.records == [Record(0, WHEEL, -120, 0, 0, 0), still], down.lines
