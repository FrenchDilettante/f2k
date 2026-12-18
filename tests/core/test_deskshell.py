"""deskshell - the desktop shell's bar: deskshell.exe (userland/deskshell) booted directly as the
initial command (the kernel command line's `-- WINNT\\system32\\deskshell.exe`, the mechanism the
fish and cmd boots use), with no FiSH beside it: the shell sets the graphics mode itself, creates
the bar and reserves its strip of the work area.

The bar is a WS_POPUP tool window docked to the bottom screen edge, as thick as the start button
plus its frame strip (30 pixels at the standard scheme on 640x480), its rect the screen's widened
by the edge metrics and cut on the bottom edge — hanging 2 pixels past the screen's left, right
and bottom, so its visible strip is 28. The work area is reserved through SystemParametersInfo
(SPI_SETWORKAREA) as the screen less the bar's band, and read back through SPI_GETWORKAREA.

The shell prints the bar's rect and the work area, both read back, then `deskshell: ready` once
its queue is idle (the bar painted); the screen is dumped then, and Alt+F4 closes the bar. On
exit the shell restores the work area to what it held before the reservation and prints the
read-back, so the session is not left with a reduced work area and no bar; it then ends with 0.
COM1 carries the evidence lines, the object audit and the clean teardown; the dump is held to
its baseline, tests/core/screens/deskshell/bar.png (`f2kboot.check_screens`: a changed screen
rewrites the baseline and fails, committing it accepts it).

    uv run pytest tests/core/test_deskshell.py
"""
from __future__ import annotations

from pathlib import Path

import pytest

import f2kboot

CMDLINE = "WINNT\\system32\\deskshell.exe"
READY = "deskshell: ready"
NAME = "deskshell"
SCREEN = f2kboot.SCREENS / NAME / "bar.png"
BASELINES = f2kboot.TESTS / "core" / "screens" / NAME
TIMEOUT = 60.0
# The evidence lines, at 640x480 with the standard scheme's metrics: the bar 30 thick on the
# bottom edge, its rect hanging 2 past the screen's left, right and bottom, the work area cut
# to the bar's top, and on exit the work area restored to the full screen.
EVIDENCE = [
    "deskshell: bar -2,452 642,482",
    "deskshell: work area 0,0 640,452",
    READY,
    "deskshell: work area restored 0,0 640,480",
]
# Each point, what it shows, the colour expected. The bar's visible strip is rows 452 to 479.
POINTS = [
    ((0, 479), "the bar's strip, bottom left", f2kboot.FACE),
    ((320, 479), "the bar's strip, bottom middle", f2kboot.FACE),
    ((639, 479), "the bar's strip, bottom right", f2kboot.FACE),
    ((320, 452), "the bar's strip, its top row", f2kboot.FACE),
    ((0, 452), "the bar's strip, top left", f2kboot.FACE),
    ((639, 452), "the bar's strip, top right", f2kboot.FACE),
    ((0, 451), "the desktop, just above the bar", f2kboot.DESKTOP),
    ((320, 451), "the desktop, just above the bar's middle", f2kboot.DESKTOP),
    ((639, 451), "the desktop, just above the bar's right", f2kboot.DESKTOP),
    ((0, 0), "the desktop, top left", f2kboot.DESKTOP),
    ((639, 0), "the desktop, top right", f2kboot.DESKTOP),
    ((320, 240), "the desktop, the middle of the screen", f2kboot.DESKTOP),
]


@pytest.mark.kernel
def test_the_bar_is_docked_and_reserves_its_strip(builder, log_path, boot_timeout):
    """The shell booted as the initial command sets the mode, makes the bar at the docked rect,
    reserves the work area's strip and reads both back on COM1; the screen shows the blue desktop
    and the bar's strip; Alt+F4 closes the bar, the shell restores the full-screen work area and
    ends with 0, and the object audit and teardown are clean."""
    build = builder([])
    program = f2kboot.BUILT_PROGRAMS / "deskshell.exe"
    assert program.exists(), f"{program} is missing: `make userland` builds and copies it"
    SCREEN.parent.mkdir(parents=True, exist_ok=True)
    SCREEN.unlink(missing_ok=True)
    step = f2kboot.ShotAndClose(READY, SCREEN)
    log, stopped = f2kboot.boot(
        build,
        image="kernel",
        cmdline=CMDLINE,
        log_path=log_path,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.teardown_audited,
        during=step,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        needs=f2kboot.command_needs(CMDLINE, "keyboard"),
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    if not step.done:
        pytest.fail(f"deskshell never said it was ready {context}", pytrace=False)
    lines, code = f2kboot.program_output(log)
    assert lines == EVIDENCE, f"deskshell's lines differ {context}"
    assert code == 0, f"deskshell's exit code {code} {context}"
    f2kboot.check_painted(log, context, [])
    image = f2kboot.read_png(SCREEN)
    for point, what, colour in POINTS:
        pixel = image.pixel(*point)
        assert pixel == colour, f"{what} at {point} is {pixel.hex()}, not {colour.hex()} (kept at {SCREEN})"
    f2kboot.check_screens(NAME, BASELINES, [SCREEN.name])
