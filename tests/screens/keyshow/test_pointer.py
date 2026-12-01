"""pointer - the mouse's pointer on the screen from the boot on, with the PS/2 mouse present:
keyshow.exe (beside this test) run by FiSH, which sets the graphics mode, on a copy of the disk with
keyshow in \\WINNT\\system32, the boot keeping its mouse (`mouse=True`: no `nomouse` option).

With a mouse the system answers SM_MOUSEPRESENT 1 and every ShowCursor count starts at 0, as on
Windows 2000, so the arrow shows without any program showing it, at the screen's centre where the
boot puts the cursor. keyshow's small window (40, 40, 160x80) leaves the centre to the bare desktop,
where the desktop thread's count rules. The screens, dumped to target/qemu/screens/pointer/:
- once keyshow is ready and the screen has settled, the arrow at the centre over the desktop
  (`centre.png`);
- after QMP `input-send-event` moves of the PS/2 mouse (relative, at most 6 pixels an axis, which
  the input path does not accelerate) to a point inside keyshow's window, the arrow there, over the
  window, and the desktop whole again at the centre (`moved.png`).
Both are compared with their committed baselines in tests/screens/keyshow/
(`f2kboot.check_screens`). Escape then ends keyshow with 0.

    uv run pytest tests/screens/keyshow/test_pointer.py
"""
from __future__ import annotations

import time
from pathlib import Path

import pytest

import f2kboot

KEYSHOW = f2kboot.BUILT_PROGRAMS / "keyshow.exe"
CMDLINE = f"{f2kboot.FISH} \\WINNT\\system32\\keyshow.exe"
READY = "keyshow: ready"
NAME = "pointer"
SCREENS = f2kboot.SCREENS / NAME
TIMEOUT = 30.0
# The screen's centre, where the boot puts the cursor, and the point inside keyshow's window the
# mouse is moved to: 40 moves of (-6, -4) from the centre.
CENTRE = (320, 240)
MOVES = 40
STEP = (-6, -4)
MOVED = (CENTRE[0] + MOVES * STEP[0], CENTRE[1] + MOVES * STEP[1])
PAUSE = 0.02
BLACK = b"\x00\x00\x00"
WHITE = b"\xff\xff\xff"
KEPT = ["centre.png", "moved.png"]


def rel(x: int, y: int) -> dict:
    return {"execute": "input-send-event",
            "arguments": {"events": [{"type": "rel", "data": {"axis": "x", "value": x}},
                                     {"type": "rel", "data": {"axis": "y", "value": y}}]}}


class Watcher:
    """The boot's `during` step: once keyshow is ready, the screen dumped at each look until the
    arrow shows at the centre and the screen has settled (two dumps alike), kept; then the mouse
    moved and the screen dumped until the arrow shows at the new place, kept; then Escape."""

    def __init__(self) -> None:
        self.step = 0
        self.previous: f2kboot.Image | None = None

    @property
    def done(self) -> bool:
        return self.step == 2

    def __call__(self, socket, log: str) -> None:
        if self.done or READY not in f2kboot.lines_of(log):
            return
        name = KEPT[self.step]
        f2kboot.screendump(socket, SCREENS / name)
        image = f2kboot.read_png(SCREENS / name)
        if self.step == 0:
            settled = self.previous is not None and image.rows == self.previous.rows
            self.previous = image
            if image.pixel(*CENTRE) != BLACK or not settled:
                return
            for _ in range(MOVES):
                f2kboot.qmp_command(socket, [rel(*STEP)])
                time.sleep(PAUSE)
            self.step = 1
        elif image.pixel(*MOVED) == BLACK and image.pixel(*CENTRE) != BLACK:
            f2kboot.press(socket, ["esc"])
            self.step = 2


@pytest.mark.kernel
def test_the_pointer_shows_from_the_boot_on(builder, log_path, boot_timeout):
    """With a mouse the arrow shows at the screen's centre over the desktop with no program having
    shown it, and follows the PS/2 mouse's moves onto a program's window; keyshow ends with 0."""
    build = builder([])
    assert KEYSHOW.exists(), f"{KEYSHOW} is missing: `make userland` builds and copies it"
    SCREENS.mkdir(parents=True, exist_ok=True)
    for name in KEPT:
        (SCREENS / name).unlink(missing_ok=True)
    watcher = Watcher()
    log, stopped = f2kboot.boot_with_programs(
        build, [KEYSHOW], log_path,
        cmdline=CMDLINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.process_ended,
        during=watcher,
        needs=f2kboot.command_needs(CMDLINE, "keyboard"),
        mouse=True,
    )
    context = f"(stopped: {stopped}, step {watcher.step})\n{f2kboot.failure_context(log_path, log)}"
    if not watcher.done:
        pytest.fail(f"the pointer's steps did not all happen {context}", pytrace=False)
    lines, code = f2kboot.program_output(log)
    assert lines[:1] == [READY], f"keyshow's lines differ {context}"
    assert code == 0, f"keyshow's exit code {code} {context}"

    centre = f2kboot.read_png(SCREENS / "centre.png")
    assert centre.pixel(*CENTRE) == BLACK, "the arrow's tip at the centre"
    assert centre.pixel(CENTRE[0] + 1, CENTRE[1] + 2) == WHITE, "the arrow's inside"
    moved = f2kboot.read_png(SCREENS / "moved.png")
    assert moved.pixel(*CENTRE) == f2kboot.DESKTOP, "the desktop whole where the arrow was"
    assert moved.pixel(*MOVED) == BLACK, "the arrow's tip at its new place"
    f2kboot.check_screens(NAME, Path(__file__).parent, KEPT)
