"""user32's drawing helpers on the screen - drawshow.exe (beside this test) run by FiSH, which sets
the graphics mode, on a copy of the disk with the system's fonts and drawshow in \\WINNT\\system32.

drawshow's WM_PAINT draws DrawStateW's texts and a monochrome X normal, disabled (embossed),
dithered (DSS_UNION) and in a red brush (DSS_MONO), prefixed texts, GrayStringW in the window
text's color and in red, DrawCaption active with a gradient, inactive and in a button, two
TabbedTextOutW lines, DrawFrameControl's check box, radio button, scroll arrow, push button and menu
check mark, a diagonal DrawEdge and a DrawTextW cut by an end ellipsis, in the System font.

Once the window shows and drawshow's queue is idle it prints `drawshow: ready`; the screen is dumped
then, to target/qemu/screens/drawshow/window.png, a few glyph-free pixels checked (the X's, the
captions' bars, the controls' edges, the diagonal), and last compared with its committed baseline,
tests/screens/drawshow/window.png (`f2kboot.check_screens`: a changed screen rewrites the baseline
and fails, committing it accepts it). Alt+F4 then closes the window, which ends drawshow with 0.

`drawshow icons` shows the icons' sheet instead (src/icons.rs): DrawIconEx's flags, a stretch and
a flicker-free brush, DrawIcon of the stock icons, DrawCaption with DC_ICON, DrawStateW's
DST_ICON and two SS_ICON statics (one SS_CENTERIMAGE), under a caption showing its small icon; its
screen is kept as tests/screens/drawshow/icons.png the same way.

    uv run pytest tests/screens/drawshow/test_drawshow.py
"""
from __future__ import annotations

from pathlib import Path

import pytest

import f2kboot

DRAWSHOW = f2kboot.BUILT_PROGRAMS / "drawshow.exe"
CMDLINE = f"{f2kboot.FISH} \\WINNT\\system32\\drawshow.exe"
READY = "drawshow: ready"
NAME = "drawshow"
SCREEN = f2kboot.SCREENS / NAME / "window.png"
TIMEOUT = 60.0
# The window: a 300x232 client area in a 3-pixel fixed frame under a 19-pixel caption (306x257),
# centred on the 640x480 screen: its client area's top left at (170, 133).
LEFT, TOP = 170, 133
WHITE = b"\xff\xff\xff"
BLACK = b"\x00\x00\x00"
SHADOW = b"\x80\x80\x80"
DKSHADOW = b"\x40\x40\x40"
FACE = b"\xd4\xd0\xc8"
ACTIVE = b"\x0a\x24\x6a"
# Each point (client coordinates), what it shows, the colour expected.
POINTS = [
    ((8, 32), "the normal X's top-left pixel, black", BLACK),
    ((12, 32), "beside the normal X's diagonal, the DC's white background", WHITE),
    ((15, 39), "the normal X's middle", BLACK),
    ((32, 32), "the disabled X's top-left pixel, in COLOR_3DSHADOW", SHADOW),
    ((36, 32), "beside the disabled X's diagonal, left as it was", WHITE),
    ((8, 88), "the active caption's left, COLOR_ACTIVECAPTION", ACTIVE),
    ((8, 110), "the inactive caption's left, COLOR_INACTIVECAPTION", SHADOW),
    ((8, 132), "the caption in a button, COLOR_3DFACE", FACE),
    ((8, 204), "the check box's sunken edge, COLOR_3DSHADOW", SHADOW),
    ((70, 204), "the push button's outer edge, COLOR_3DHILIGHT", WHITE),
    ((109, 221), "the push button's far corner, COLOR_3DDKSHADOW", DKSHADOW),
    ((90, 212), "the push button's face, COLOR_3DFACE", FACE),
    ((159, 223), "the diagonal's outer line, COLOR_3DDKSHADOW", DKSHADOW),
    ((158, 223), "the diagonal's inner line, COLOR_3DSHADOW", SHADOW),
]


ICONS_SCREEN = f2kboot.SCREENS / NAME / "icons.png"
NAVY = b"\x00\x00\x80"
RED = b"\xff\x00\x00"
YELLOW = b"\xff\xff\x00"
BLUE = b"\x00\x00\xff"
# The icons' sheet: each point (client coordinates), what it shows, the colour expected.
ICON_POINTS = [
    ((8, 8), "DI_NORMAL's transparent corner, the white client area", WHITE),
    ((16, 16), "DI_NORMAL's pixel (8, 8), VGA red", RED),
    ((32, 8), "DI_MASK's transparent corner, the mask's white", WHITE),
    ((47, 23), "DI_MASK's opaque corner, the mask's black", BLACK),
    ((56, 8), "DI_IMAGE's transparent corner, the color image's black", BLACK),
    ((96, 24), "the 32x32 stretch's pixel (8, 8) doubled, VGA red", RED),
    ((120, 8), "the flicker-free brush under the transparent corner, yellow", YELLOW),
    ((8, 92), "the active caption's left, COLOR_ACTIVECAPTION", ACTIVE),
    ((10, 96), "the caption's small application icon's title bar, navy", NAVY),
    ((3, -15), "the window's own caption: its small icon's title bar, navy", NAVY),
    ((96, 140), "the SS_ICON static's transparent corner, its COLOR_3DFACE background", FACE),
    ((104, 148), "the SS_ICON static's IDI_HAND, red", RED),
    ((140, 140), "the SS_CENTERIMAGE static's corner, COLOR_3DFACE", FACE),
    ((162, 162), "the SS_CENTERIMAGE static's IDI_QUESTION centred, its blue mark", BLUE),
]


class ShotAndClose:
    """The boot's `during` step: once drawshow's ready line is on COM1, the screen saved, then
    Alt+F4 typed."""

    def __init__(self, screen: Path = SCREEN) -> None:
        self.done = False
        self.screen = screen

    def __call__(self, socket, log: str) -> None:
        if self.done or READY not in f2kboot.lines_of(log):
            return
        f2kboot.screendump(socket, self.screen)
        f2kboot.press(socket, ["alt-f4"])
        self.done = True


def run_sheet(builder, log_path, boot_timeout, screen: Path, cmdline: str, points) -> None:
    """drawshow run with `cmdline`, its screen kept at `screen`, `points` checked on it and the
    screen compared with its baseline."""
    build = builder([])
    assert DRAWSHOW.exists(), f"{DRAWSHOW} is missing: `make userland` builds and copies it"
    screen.parent.mkdir(parents=True, exist_ok=True)
    screen.unlink(missing_ok=True)
    step = ShotAndClose(screen)
    log, stopped = f2kboot.boot_with_programs(
        build, [DRAWSHOW], log_path, fonts=True,
        cmdline=cmdline,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.process_ended,
        during=step,
        needs=f2kboot.command_needs(cmdline, "keyboard"),
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    if not step.done:
        pytest.fail(f"drawshow never said it was ready {context}", pytrace=False)
    lines, code = f2kboot.program_output(log)
    assert lines == [READY], f"drawshow's lines differ {context}"
    assert code == 0, f"drawshow's exit code {code} {context}"
    image = f2kboot.read_png(screen)
    for point, what, colour in points:
        pixel = image.pixel(LEFT + point[0], TOP + point[1])
        assert pixel == colour, f"{what} at {point} is {pixel.hex()}, not {colour.hex()} (kept at {screen})"
    f2kboot.check_screens(NAME, Path(__file__).parent, [screen.name])


@pytest.mark.kernel
def test_the_drawing_helpers_on_the_screen(builder, log_path, boot_timeout):
    """The window shows the drawing helpers' output; Alt+F4 closes it and drawshow ends with 0."""
    run_sheet(builder, log_path, boot_timeout, SCREEN, CMDLINE, POINTS)


@pytest.mark.kernel
def test_the_icons_on_the_screen(builder, log_path, boot_timeout):
    """The icons' sheet: DrawIconEx's flags, DrawIcon, DrawCaption's DC_ICON, DST_ICON, SS_ICON
    statics, the caption's own icon."""
    run_sheet(builder, log_path, boot_timeout, ICONS_SCREEN, f"{CMDLINE} icons", ICON_POINTS)
