"""cursors on the screen - win32k's software pointer: cursorshow.exe (beside this test) run by FiSH,
which sets the graphics mode, on a copy of the disk with cursorshow in \\WINNT\\system32.

cursorshow's popup covers the screen with a pattern (colored stripes crossed by white lines). Each
key typed through QEMU's monitor takes its next step (src/lib.rs), and each step's screen is dumped
to target/qemu/screens/cursorshow/:
- the pattern alone, the cursor hidden: every queue's ShowCursor count starts at -1, as on a
  machine without a mouse (`pattern.png`);
- ShowCursor(TRUE), the cursor put at the spot, then each stock cursor set there: the dumps differ
  from the pattern only around the spot, and a 64x64 tile about the spot from each is laid out in
  one sheet, five to a row (`shapes.png`);
- the arrow again, and an orange rectangle drawn under it through a window DC, crossing its image:
  the arrow is drawn over the rectangle (`filled.png`);
- the cursor moved away: the rectangle shows whole where the arrow was, the save-under having
  taken the rectangle's pixels (`moved.png`);
- a cursor of the program's own (CreateCursor) set there: its own AND and XOR bits drawn about its
  hotspot, a white-edged black square inverting the screen at its centre (`own.png`);
- ShowCursor(FALSE): the screen is the moved one without the arrow, and the pattern but for the
  rectangle (`hidden.ppm`, checked against the others, not kept).
The screens only checked (the shapes' and the hidden one) are dumped as PPM, which reads back in
no time; the kept ones as PNG.
The kept ones are compared with their committed baselines in tests/screens/cursorshow/
(`f2kboot.check_screens`: a changed screen rewrites the baseline and fails, committing it accepts
it). The last key closes the window, which ends cursorshow with 0. Its lines (COM1, the kernel
option `redirected`) are compared line for line.

    uv run pytest tests/screens/cursorshow/test_cursorshow.py
"""
from __future__ import annotations

from pathlib import Path

import pytest

import f2kboot

CURSORSHOW = f2kboot.BUILT_PROGRAMS / "cursorshow.exe"
CMDLINE = f"{f2kboot.FISH} \\WINNT\\system32\\cursorshow.exe"
NAME = "cursorshow"
SCREENS = f2kboot.SCREENS / NAME
TIMEOUT = 60.0
CURSORS = ["IDC_ARROW", "IDC_IBEAM", "IDC_WAIT", "IDC_CROSS", "IDC_UPARROW", "IDC_SIZEALL",
           "IDC_SIZENWSE", "IDC_SIZENESW", "IDC_SIZEWE", "IDC_SIZENS", "IDC_NO", "IDC_HAND",
           "IDC_APPSTARTING", "IDC_HELP", "IDC_ICON"]
SHAPE_LINES = [f"cursorshow: {name} true" for name in CURSORS]
# Each step: the line it waits for (after the step before's), the screen it saves, then a key.
# The screens only checked here (the shapes', the hidden one) are dumped as PPM, which reads back
# at once; the kept ones as PNG, for the baselines.
STEPS = ([("cursorshow: ready", "pattern.png")]
         + [(line, f"shape-{index:02}.ppm") for index, line in enumerate(SHAPE_LINES)]
         + [("cursorshow: filled", "filled.png"), ("cursorshow: moved", "moved.png"),
            ("cursorshow: own true", "own.png"), ("cursorshow: hidden -1", "hidden.ppm")])
EXPECTED = (["cursorshow: ready", "ShowCursor(TRUE) = 0"] + SHAPE_LINES
            + ["cursorshow: filled", "cursorshow: moved", "cursorshow: own true",
               "cursorshow: hidden -1"])
# src/lib.rs's places: the spot (the hotspot's place for every shape), the place it moves away
# to, the rectangle drawn under the arrow, its color (COLORREF 0x0080FF as RGB).
SPOT = (300, 200)
AWAY = (420, 300)
FILL = (280, 180, 316, 222)
ORANGE = b"\xff\x80\x00"
BLACK = b"\x00\x00\x00"
WHITE = b"\xff\xff\xff"
# The tile about the spot each shape's dump gives the sheet, and the sheet's layout.
TILE = 64
COLUMNS = 5
KEPT = ["pattern.png", "shapes.png", "filled.png", "moved.png", "own.png"]
# The own cursor's square about its hotspot (src/lib.rs's own_pixel): its edge's top-left pixel,
# a pixel inside it, and how far the square reaches from the hotspot.
OWN_EDGE = (AWAY[0] - 8, AWAY[1] - 8)
OWN_INSIDE = (AWAY[0] - 5, AWAY[1] - 5)
OWN_REACH = 16


class ShotAndKey:
    """The boot's `during` step: each of STEPS taken once its line is on COM1, in order."""

    def __init__(self) -> None:
        self.next = 0
        self.seen = 0

    @property
    def done(self) -> bool:
        return self.next == len(STEPS)

    def __call__(self, socket, log: str) -> None:
        if self.done:
            return
        wait, screen = STEPS[self.next]
        lines = f2kboot.lines_of(log)
        try:
            self.seen = lines.index(wait, self.seen) + 1
        except ValueError:
            return
        dump(socket, SCREENS / screen)
        f2kboot.press(socket, ["spc"])
        self.next += 1


def dump(socket, path: Path) -> None:
    """The screen dumped to `path`, in the format its suffix names (png or ppm)."""
    f2kboot.qmp_command(socket, [{"execute": "screendump",
                                  "arguments": {"filename": str(path),
                                                "format": path.suffix[1:]}}])


def read_ppm(path: Path) -> f2kboot.Image:
    """A binary PPM (P6, 8 bits) as QEMU's screendump writes it."""
    data = path.read_bytes()
    magic, width, height, depth, pixels = data.split(maxsplit=4)
    if magic != b"P6" or depth != b"255":
        raise ValueError(f"{path}: not an 8-bit binary PPM")
    width, height = int(width), int(height)
    stride = 3 * width
    return f2kboot.Image(width, height, [pixels[y * stride:(y + 1) * stride] for y in range(height)])


def differing(a: f2kboot.Image, b: f2kboot.Image) -> list[tuple[int, int]]:
    """The pixels where two screens differ."""
    return [(x, y) for y in range(a.height) if a.rows[y] != b.rows[y]
            for x in range(a.width) if a.pixel(x, y) != b.pixel(x, y)]


def inside(points, left: int, top: int, right: int, bottom: int) -> bool:
    return all(left <= x < right and top <= y < bottom for x, y in points)


def sheet(shapes: list[f2kboot.Image]) -> f2kboot.Image:
    """The tiles about the spot of `shapes`' screens, COLUMNS to a row."""
    rows_count = -(-len(shapes) // COLUMNS)
    left, top = SPOT[0] - TILE // 2, SPOT[1] - TILE // 2
    rows = []
    for row in range(rows_count):
        for y in range(TILE):
            line = b""
            for column in range(COLUMNS):
                index = row * COLUMNS + column
                if index < len(shapes):
                    line += shapes[index].rows[top + y][3 * left:3 * (left + TILE)]
                else:
                    line += bytes(3 * TILE)
            rows.append(line)
    return f2kboot.Image(TILE * COLUMNS, TILE * rows_count, rows)


@pytest.mark.kernel
def test_the_cursors_on_the_screen(builder, log_path, boot_timeout):
    """The pattern shows without a cursor; each stock cursor is drawn at the spot and nowhere else;
    a rectangle drawn under the arrow leaves the arrow on top, and shows whole once it moves away;
    hidden, the screen is the pattern and the rectangle; cursorshow ends with 0."""
    build = builder([])
    assert CURSORSHOW.exists(), f"{CURSORSHOW} is missing: `make userland` builds and copies it"
    SCREENS.mkdir(parents=True, exist_ok=True)
    for _, screen in STEPS:
        (SCREENS / screen).unlink(missing_ok=True)
    typist = ShotAndKey()
    log, stopped = f2kboot.boot_with_programs(
        build, [CURSORSHOW], log_path,
        cmdline=CMDLINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.process_ended,
        during=typist,
        needs=f2kboot.command_needs(CMDLINE, "keyboard"),
    )
    context = f"(stopped: {stopped}, step {typist.next})\n{f2kboot.failure_context(log_path, log)}"
    if not typist.done:
        pytest.fail(f"cursorshow's steps did not all happen {context}", pytrace=False)
    lines, code = f2kboot.program_output(log)
    assert lines == EXPECTED, f"cursorshow's lines differ {context}"
    assert code == 0, f"cursorshow's exit code {code} {context}"

    pattern = f2kboot.read_png(SCREENS / "pattern.png")
    shapes = [read_ppm(SCREENS / f"shape-{index:02}.ppm") for index in range(len(CURSORS))]
    half = TILE // 2
    for name, shape in zip(CURSORS, shapes):
        drawn = differing(pattern, shape)
        assert drawn, f"{name}: drawn"
        assert inside(drawn, SPOT[0] - half, SPOT[1] - half, SPOT[0] + half, SPOT[1] + half), \
            f"{name}: drawn about the spot only"
    f2kboot.write_png(SCREENS / "shapes.png", sheet(shapes))

    filled = f2kboot.read_png(SCREENS / "filled.png")
    assert filled.pixel(*SPOT) == BLACK, "the arrow's tip, over the rectangle"
    assert filled.pixel(SPOT[0] + 1, SPOT[1] + 2) == WHITE, "the arrow's inside"
    assert filled.pixel(FILL[0] + 2, FILL[1] + 2) == ORANGE, "the rectangle"

    moved = f2kboot.read_png(SCREENS / "moved.png")
    left, top, right, bottom = FILL
    assert all(moved.pixel(x, y) == ORANGE for y in range(top, bottom) for x in range(left, right)), \
        "the rectangle whole where the arrow was"
    assert moved.pixel(*AWAY) == BLACK, "the arrow's tip at its new place"

    own = f2kboot.read_png(SCREENS / "own.png")
    assert own.pixel(*OWN_EDGE) == WHITE, "the own cursor's edge"
    assert own.pixel(*OWN_INSIDE) == BLACK, "the own cursor's inside"
    assert own.pixel(*AWAY) == bytes(255 - c for c in pattern.pixel(*AWAY)), \
        "the screen inverted at the own cursor's hotspot"
    assert inside(differing(moved, own), AWAY[0] - OWN_REACH, AWAY[1] - OWN_REACH,
                  AWAY[0] + 32, AWAY[1] + 32), "the own cursor drawn about the spot only"

    hidden = read_ppm(SCREENS / "hidden.ppm")
    assert inside(differing(moved, hidden), AWAY[0], AWAY[1], AWAY[0] + 32, AWAY[1] + 32), \
        "hidden: the arrow's pixels put back, nothing else"
    assert inside(differing(pattern, hidden), *FILL), "hidden: the pattern but for the rectangle"
    f2kboot.check_screens(NAME, Path(__file__).parent, KEPT)
