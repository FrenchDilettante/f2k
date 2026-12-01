"""menumouse - the menu loop driven by the PS/2 mouse, through QEMU's monitor: menushow.exe (beside
this test) run by FiSH, as test_nonclient.py runs it, its menu bar clicked instead of typed into.

QEMU's PS/2 mouse is relative: each step first moves the pointer far up and left (the screen's
corner stops it at (0, 0)), then to its point in moves of at most 6 pixels an axis, which the input
path does not accelerate (its threshold is 6), each move a QMP command of its own so no two merge
into one packet. The window is test_nonclient.py's: its menu bar's row is y 140-158 and View, its
second item, spans about x 222-256; View's popup opens under it, Scientific's row about y 179-195.

The steps, each once the lines before it are on COM1:
- a press on View, then its release: the loop starts from the press (WM_SYSCOMMAND SC_MOUSEMENU |
  HTMENU, the point in lParam), View selected by the mouse (MF_MOUSESELECT) and its popup open,
  nothing selected in it;
- a move onto Scientific selects it (its row highlighted: a pixel left of the pointer checked);
- a click on it chooses it: the loop ends, WM_COMMAND 304 after;
- a press on View again opens the popup, and a press in the client area, outside the menus, ends
  the loop with no command;
- Alt+F4 closes the window, which ends menushow with 0.

menushow prints the menu messages its procedure receives on COM1 (`redirected`), WM_ENTERIDLE's left
out of the comparison.

    uv run pytest tests/screens/menushow/test_menumouse.py
"""
from __future__ import annotations

import time

import pytest

import f2kboot

MENUSHOW = f2kboot.BUILT_PROGRAMS / "menushow.exe"
CMDLINE = f"{f2kboot.FISH} \\WINNT\\system32\\menushow.exe"
READY = "menushow: ready"
NAME = "menumouse"
SCREENS = f2kboot.SCREENS / NAME
TIMEOUT = 90.0
# The points: View on the bar, Scientific in View's popup, and the client area's lower right.
VIEW = (238, 149)
SCIENTIFIC = (300, 187)
CLIENT = (430, 340)
# A point of Scientific's row left of the pointer (which may be drawn over the point it rests on).
SCIENTIFIC_ROW = (240, 187)
HIGHLIGHT = b"\x0a\x24\x6a"
# The largest move the input path does not accelerate, and the pause between moves.
STEP = 6
PAUSE = 0.02
VIEW_LPARAM = VIEW[0] | VIEW[1] << 16


def rel(x: int, y: int) -> dict:
    return {"execute": "input-send-event",
            "arguments": {"events": [{"type": "rel", "data": {"axis": "x", "value": x}},
                                     {"type": "rel", "data": {"axis": "y", "value": y}}]}}


def button(down: bool) -> dict:
    return {"execute": "input-send-event",
            "arguments": {"events": [{"type": "btn", "data": {"down": down, "button": "left"}}]}}


def move_to(socket, point: tuple[int, int]) -> None:
    """The pointer to `point`: to the screen's corner, then there in unaccelerated moves."""
    for _ in range(4):
        f2kboot.qmp_command(socket, [rel(-400, -400)])
        time.sleep(PAUSE)
    x, y = point
    while x or y:
        dx, dy = min(x, STEP), min(y, STEP)
        f2kboot.qmp_command(socket, [rel(dx, dy)])
        time.sleep(PAUSE)
        x, y = x - dx, y - dy


def click(socket, *, down: bool = True, up: bool = True) -> None:
    if down:
        f2kboot.qmp_command(socket, [button(True)])
    if up:
        time.sleep(PAUSE)
        f2kboot.qmp_command(socket, [button(False)])


def at_view(socket) -> None:
    move_to(socket, VIEW)
    click(socket)


def at_scientific(socket) -> None:
    move_to(socket, SCIENTIFIC)


def shot_and_click(socket) -> None:
    f2kboot.screendump(socket, SCREENS / "selected.png")
    click(socket)


def outside(socket) -> None:
    move_to(socket, CLIENT)
    click(socket)


def close(socket) -> None:
    f2kboot.press(socket, ["alt-f4"])


# Each step: the lines it waits for, in order after the step before's, then what it does.
STEPS = [
    ([READY], at_view),
    (["WM_INITMENUPOPUP View position 1 system 0", "WM_ENTERIDLE 2"], at_scientific),
    (["WM_MENUSELECT 304 flags 0x8080 View", "WM_ENTERIDLE 2"], shot_and_click),
    (["menushow: settled"], at_view),
    (["WM_INITMENUPOPUP View position 1 system 0", "WM_ENTERIDLE 2"], outside),
    (["WM_EXITMENULOOP 0"], close),
]
OPENED = [
    f"WM_SYSCOMMAND 0xF095 lParam={VIEW_LPARAM}",
    "WM_ENTERMENULOOP 0",
    "WM_INITMENU the bar",
    "WM_MENUSELECT 1 flags 0x8090 the bar",
    "WM_INITMENUPOPUP View position 1 system 0",
]
EXPECTED = [
    READY,
    *OPENED,
    "WM_MENUSELECT 304 flags 0x8080 View",
    "WM_UNINITMENUPOPUP View",
    "WM_MENUSELECT 0 flags 0xFFFF NULL",
    "WM_EXITMENULOOP 0",
    "WM_COMMAND id=304 code=0",
    "menushow: settled",
    *OPENED,
    "WM_UNINITMENUPOPUP View",
    "WM_MENUSELECT 0 flags 0xFFFF NULL",
    "WM_EXITMENULOOP 0",
    "WM_SYSCOMMAND 0xF060 lParam=0",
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
def test_the_menu_bar_by_mouse(builder, log_path, boot_timeout):
    """A click on View opens its popup, a move onto Scientific selects it and a click chooses it;
    a click on View and a press outside the menus cancel; Alt+F4 closes the window."""
    build = builder([])
    assert MENUSHOW.exists(), f"{MENUSHOW} is missing: `make userland` builds and copies it"
    SCREENS.mkdir(parents=True, exist_ok=True)
    (SCREENS / "selected.png").unlink(missing_ok=True)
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
    selected = f2kboot.read_png(SCREENS / "selected.png")
    assert selected.pixel(*SCIENTIFIC_ROW) == HIGHLIGHT, "Scientific highlighted under the mouse"
