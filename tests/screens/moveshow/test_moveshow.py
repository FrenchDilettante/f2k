"""moveshow - what windows leave behind: moveshow.exe (beside this test) run by FiSH, which sets the
graphics mode, on a copy of the disk with the system's fonts and moveshow in \\WINNT\\system32.

moveshow makes seven top-level windows over the desktop and over one another (its README), and once
they have painted moves one with MoveWindow, moves and sizes another, hides a third, destroys a
fourth and minimizes a fifth, then prints `moveshow: ready` once its queue is idle. The window
manager repaints, as Windows 2000's SetWindowPos does: a moved window's bits copied to its new
place, what a window left given to the windows beneath it (invalidated there, their frames
included) and to the desktop (painted with COLOR_DESKTOP at once), never over a window above.

The screen is dumped then, to target/qemu/screens/moveshow/window.png, a few pixels checked (the
desktop, the teal window beneath, the white windows, the maroon one above, a frame against its own
untouched part; never a glyph's), and last compared with its committed baseline,
tests/screens/moveshow/window.png (`f2kboot.check_screens`: a changed screen rewrites the baseline
and fails, committing it accepts it). Alt+F4 then closes the foreground window, which ends
moveshow with 0.

    uv run pytest tests/screens/moveshow/test_moveshow.py
"""
from __future__ import annotations

from pathlib import Path

import pytest

import f2kboot

MOVESHOW = f2kboot.BUILT_PROGRAMS / "moveshow.exe"
CMDLINE = f"{f2kboot.FISH} \\WINNT\\system32\\moveshow.exe"
READY = "moveshow: ready"
NAME = "moveshow"
SCREEN = f2kboot.SCREENS / NAME / "window.png"
TIMEOUT = 60.0
DESKTOP = b"\x3a\x6e\xa5"
TEAL = b"\x00\x80\x80"
WHITE = b"\xff\xff\xff"
MAROON = b"\x80\x00\x00"
# Each point, what it shows, the colour expected. Beneath's client area is (43, 62)-(317, 237).
POINTS = [
    ((250, 170), "Beneath's client area, where Moved was", TEAL),
    ((350, 190), "the desktop, where Moved was", DESKTOP),
    ((260, 250), "the desktop, where Moved was below Beneath", DESKTOP),
    ((360, 160), "Above, over where Moved was: left alone", MAROON),
    ((380, 260), "Moved's client area at its new place, its bits copied", WHITE),
    ((430, 50), "the desktop, where Sized's top left was", DESKTOP),
    ((590, 170), "the desktop, where Sized's bottom right was", DESKTOP),
    ((500, 110), "Sized's client area at its new size", WHITE),
    ((100, 220), "Beneath's client area, where the hidden popup was", TEAL),
    ((100, 280), "the desktop, where the hidden popup was", DESKTOP),
    ((260, 370), "the desktop, where the destroyed popup was", DESKTOP),
    ((540, 390), "the desktop, where Minimized was", DESKTOP),
]
# Beneath's frame, where a window covered it, against the same edge where nothing did.
FRAMES = [
    ((319, 170), (319, 60), "Beneath's right edge, where Moved was"),
    ((318, 170), (318, 60), "Beneath's right edge's inner pixel, where Moved was"),
    ((100, 239), (50, 239), "Beneath's bottom edge, where the hidden popup was"),
    ((250, 239), (50, 239), "Beneath's bottom edge, where Moved was"),
]


@pytest.mark.kernel
def test_what_windows_leave_is_repainted(builder, log_path, boot_timeout):
    """A move, a move with a size, a hide, a destroy and a minimize leave the desktop's colour and
    the window beneath (its frame included) where the windows were, no ghost of their old places,
    and the window above untouched; Alt+F4 then ends moveshow with 0."""
    build = builder([])
    assert MOVESHOW.exists(), f"{MOVESHOW} is missing: `make userland` builds and copies it"
    SCREEN.parent.mkdir(parents=True, exist_ok=True)
    SCREEN.unlink(missing_ok=True)
    step = f2kboot.ShotAndClose(READY, SCREEN)
    log, stopped = f2kboot.boot_with_programs(
        build, [MOVESHOW], log_path, fonts=True,
        cmdline=CMDLINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.process_ended,
        during=step,
        needs=f2kboot.command_needs(CMDLINE, "keyboard"),
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    if not step.done:
        pytest.fail(f"moveshow never said it was ready {context}", pytrace=False)
    lines, code = f2kboot.program_output(log)
    assert lines == [READY], f"moveshow's lines differ {context}"
    assert code == 0, f"moveshow's exit code {code} {context}"
    image = f2kboot.read_png(SCREEN)
    for point, what, colour in POINTS:
        pixel = image.pixel(*point)
        assert pixel == colour, f"{what} at {point} is {pixel.hex()}, not {colour.hex()} (kept at {SCREEN})"
    for point, untouched, what in FRAMES:
        pixel, expected = image.pixel(*point), image.pixel(*untouched)
        assert pixel == expected, (
            f"{what} at {point} is {pixel.hex()}, not {expected.hex()} as at {untouched} (kept at {SCREEN})"
        )
    f2kboot.check_screens(NAME, Path(__file__).parent, [SCREEN.name])
