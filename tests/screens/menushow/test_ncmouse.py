"""ncmouse - the non-client area by the PS/2 mouse, through QEMU's monitor: menushow.exe (beside
this test) run by FiSH, as test_nonclient.py runs it, its window dragged by its caption and closed
by its close button.

menushow's window (calc's styles: a fixed frame, a caption with the system menu and a minimize box)
is centred on the 640x480 screen at (187, 118), 266 by 244: its caption bar is y 121-139 from x 190,
its close button's cell x 432-449. QEMU's PS/2 mouse is relative, driven as test_menumouse.py drives
it: each point reached from the screen's corner in moves of at most 6 pixels an axis, which the input
path does not accelerate.

The steps, each once the lines before it are on COM1:
- a press on the caption, ten moves of (6, 4) with the button held, the release: the default
  procedure's move loop (WM_SYSCOMMAND SC_MOVE | HTCAPTION, the press's point in lParam;
  WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE) moves the window by (60, 40), its contents shown as it goes;
- the screen dumped (`moved.png`, in target/qemu/screens/ncmouse/): the caption's gradient starts at
  its new place, the old place is the desktop again;
- a click on the close button, now at (500, 170): released over it, SC_CLOSE (the press's point),
  which closes the window and ends menushow with 0.

    uv run pytest tests/screens/menushow/test_ncmouse.py
"""
from __future__ import annotations

import time

import pytest

import f2kboot
from test_menumouse import click, move_to

MENUSHOW = f2kboot.BUILT_PROGRAMS / "menushow.exe"
CMDLINE = f"{f2kboot.FISH} \\WINNT\\system32\\menushow.exe"
READY = "menushow: ready"
NAME = "ncmouse"
SCREENS = f2kboot.SCREENS / NAME
TIMEOUT = 90.0
PAUSE = 0.02
# The press on the caption, the drag's moves (each unaccelerated) and where the close button is then.
CAPTION = (300, 128)
MOVES = 10
STEP = (6, 4)
DRAG = (MOVES * STEP[0], MOVES * STEP[1])
CLOSE = (500, 170)
# The caption bar's first pixel before and after the move: the active caption's color (the gradient's
# left end) after, the desktop's before.
BEFORE = (191, 122)
AFTER = (BEFORE[0] + DRAG[0], BEFORE[1] + DRAG[1])
ACTIVE_CAPTION = b"\x0a\x24\x6a"


def rel(x: int, y: int) -> dict:
    return {"execute": "input-send-event",
            "arguments": {"events": [{"type": "rel", "data": {"axis": "x", "value": x}},
                                     {"type": "rel", "data": {"axis": "y", "value": y}}]}}


def drag(socket) -> None:
    move_to(socket, CAPTION)
    click(socket, up=False)
    for _ in range(MOVES):
        time.sleep(PAUSE)
        f2kboot.qmp_command(socket, [rel(*STEP)])
    time.sleep(PAUSE)
    click(socket, down=False)


def shot_and_close(socket) -> None:
    # The window and the desktop under its old place repainted.
    time.sleep(0.5)
    f2kboot.screendump(socket, SCREENS / "moved.png")
    move_to(socket, CLOSE)
    click(socket)


STEPS = [
    ([READY], drag),
    (["WM_EXITSIZEMOVE"], shot_and_close),
]
EXPECTED = [
    READY,
    f"WM_SYSCOMMAND 0xF012 lParam={CAPTION[0] | CAPTION[1] << 16}",
    "WM_ENTERSIZEMOVE",
    "WM_EXITSIZEMOVE",
    f"WM_SYSCOMMAND 0xF060 lParam={CLOSE[0] | CLOSE[1] << 16}",
]


class Clicker:
    """The boot's `during` step: each of STEPS taken once its lines are on COM1, in order."""

    def __init__(self) -> None:
        self.next = 0
        self.seen = 0

    @property
    def done(self) -> bool:
        return self.next == len(STEPS)

    def __call__(self, socket, log: str) -> None:
        if self.done:
            return
        waits, action = STEPS[self.next]
        lines = f2kboot.lines_of(log)
        at = self.seen
        for wait in waits:
            try:
                at = lines.index(wait, at) + 1
            except ValueError:
                return
        self.seen = at
        action(socket)
        self.next += 1


@pytest.mark.kernel
def test_the_caption_by_mouse(builder, log_path, boot_timeout):
    """A drag on the caption moves the window with its contents; a click on the close button
    closes it, which ends menushow."""
    build = builder([])
    assert MENUSHOW.exists(), f"{MENUSHOW} is missing: `make userland` builds and copies it"
    SCREENS.mkdir(parents=True, exist_ok=True)
    (SCREENS / "moved.png").unlink(missing_ok=True)
    clicker = Clicker()
    log, stopped = f2kboot.boot_with_programs(
        build, [MENUSHOW], log_path, fonts=True,
        cmdline=CMDLINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.process_ended,
        during=clicker,
        needs=f2kboot.command_needs(CMDLINE, "keyboard"),
        mouse=True,
    )
    context = f"(stopped: {stopped}, step {clicker.next})\n{f2kboot.failure_context(log_path, log)}"
    if not clicker.done:
        pytest.fail(f"menushow's steps did not all happen {context}", pytrace=False)
    lines, code = f2kboot.program_output(log)
    lines = [line for line in lines if not line.startswith("WM_ENTERIDLE")]
    assert lines == EXPECTED, f"menushow's lines differ {context}"
    assert code == 0, f"menushow's exit code {code} {context}"
    moved = f2kboot.read_png(SCREENS / "moved.png")
    assert moved.pixel(*AFTER) == ACTIVE_CAPTION, "the caption at its new place"
    assert moved.pixel(*BEFORE) != ACTIVE_CAPTION, "the old place repainted"
