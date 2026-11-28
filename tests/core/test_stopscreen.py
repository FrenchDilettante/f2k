"""stop screen - the kernel's stop (kernel/src/bugcheck.rs, Windows 2000's KeBugCheckEx): each way
the kernel stops draws the stop screen, bright white on blue, and with the debug port writes the
STOP line to COM1 once the screen is drawn.

Most boots are the `stop-test` build's, stopped on purpose by its kernel option `stoptest=<kind>`
once the boot is done (kernel/src/boot/diagnostics.rs), each through the path a real fault takes:

- `pagefault`: a read of a kernel address nothing maps, 0x50 PAGE_FAULT_IN_NONPAGED_AREA;
- `doublefault`: a fault whose delivery faults, 0x7F UNEXPECTED_KERNEL_MODE_TRAP with 8;
- `panic`: a kernel panic, 0x1E KMODE_EXCEPTION_NOT_HANDLED with a breakpoint's status;
- `pfn`: the frame database audit's verdict on a broken list, 0x4E PFN_LIST_CORRUPT.

Two need no trigger: a program not on the volume is 0x6F SESSION3_INITIALIZATION_FAILED, and a
boot with no volume at all (the disk on the IDE controller, the IDE driver not started) is 0x7B
INACCESSIBLE_BOOT_DEVICE. The fault-ud and fault-gp kernel cases hold #UD and #GP's 0x1E line.

In text mode the text page is read through QMP once the STOP line is on COM1: its row 1 is the STOP
line, row 2 the code's name, row 4 the stop screen's first sentence, and every cell is 0x1F. In a
graphics mode (`stoptest=graphics`: the default mode set, then a stop) the screen is dumped: the
background is the text screen's blue wherever no text is (the corners, the rows below the cells),
the rows of text hold white, and the dump is held to its baseline, tests/core/screens/stop.png
(`f2kboot.check_screens`).

    uv run pytest tests/core/test_stopscreen.py
"""
from __future__ import annotations

import re
from pathlib import Path

import pytest

import f2kboot

FEATURES = ["stop-test"]
MISSING = "NOSUCH.EXE"
# The stop screen's colours, its first sentence, and the STOP line on COM1 (the code's name after it).
ATTRIBUTE = 0x1F
STOPPED = "F2K stopped after an error it cannot recover from. Restart the machine."
STOP = re.compile(r"^(STOP: 0x[0-9A-F]{8} \((?:0x[0-9A-F]{8}, ){3}0x[0-9A-F]{8}\)) (\w+)$")
# The graphics mode's blue and white (the text screen's 1 and 15), as the dump's RGB bytes.
BLUE = b"\x00\x00\xaa"
WHITE = b"\xff\xff\xff"
CELL_HEIGHT = 16
TEXT_ROWS = 25
SCREENS = f2kboot.TESTS / "core" / "screens"
NAME = "stopscreen"


def stop_line(log: str) -> re.Match[str] | None:
    return next((match for line in f2kboot.lines_of(log) if (match := STOP.match(line))), None)


def stopped(log: str) -> bool:
    return stop_line(log) is not None


# Each case: its kernel option (none: a stop the boot reaches by itself), its command line, the STOP
# line it shows, the name, and a line the screen shows below the sentences (none: no such line).
CASES = {
    "pagefault": ("stoptest=pagefault", None,
                  r"STOP: 0x00000050 \(0xCE800000, 0x00000000, 0x8[0-9A-F]{7}, 0x00000000\)",
                  "PAGE_FAULT_IN_NONPAGED_AREA", "CPU exception: vector 14 "),
    "doublefault": ("stoptest=doublefault", None,
                    r"STOP: 0x0000007F \(0x00000008, 0x00000000, 0x00000000, 0x00000000\)",
                    "UNEXPECTED_KERNEL_MODE_TRAP", "CPU exception: vector 8 "),
    "panic": ("stoptest=panic", None,
              r"STOP: 0x0000001E \(0x80000003, 0x00000000, 0x00000000, 0x00000000\)",
              "KMODE_EXCEPTION_NOT_HANDLED", "KERNEL PANIC: panicked at "),
    "pfn": ("stoptest=pfn", None,
            r"STOP: 0x0000004E \(0x00000001, 0x00000002, 0x00000000, 0x00000000\)",
            "PFN_LIST_CORRUPT", "frame database audit: TotalMismatch"),
    "program": ("", MISSING,
                r"STOP: 0x0000006F \(0xC0000034, 0x00000000, 0x00000000, 0x00000000\)",
                "SESSION3_INITIALIZATION_FAILED", "image file "),
    "volume": ("subsys=pci", None,
               r"STOP: 0x0000007B \(0x00000000, 0xC000000E, 0x00000000, 0x00000000\)",
               "INACCESSIBLE_BOOT_DEVICE", "kernel32.dll not read: no boot volume"),
}


@pytest.mark.kernel
@pytest.mark.parametrize("kind", list(CASES))
def test_the_stop_screen_in_text_mode(builder, log_path, boot_timeout, kind):
    """The stop's line on COM1, and the same on the text page, in the stop screen's colours."""
    option, cmdline, line, name, said = CASES[kind]
    screens: list[f2kboot.TextScreen] = []
    log, reason = f2kboot.boot(
        builder(FEATURES),
        image="kernel",
        cmdline=cmdline,
        log_path=log_path,
        timeout=boot_timeout(f2kboot.CORPUS_TIMEOUT),
        done=stopped,
        kernel_options=option,
        # The volume case boots the IDE disk with the IDE driver left out: no volume is found.
        storage="ide" if kind == "volume" else None,
        needs=[] if kind != "volume" else None,
        observe=lambda socket: screens.append(f2kboot.read_text_screen(socket)),
    )
    context = f"(stopped: {reason})\n{f2kboot.failure_context(log_path, log)}"
    match = stop_line(log)
    assert match is not None, f"no STOP line\n{context}"
    assert re.fullmatch(line, match.group(1)), f"{match.group(0)!r}, expected {line!r}\n{context}"
    assert match.group(2) == name, context
    assert screens, f"the screen was not read\n{context}"
    screen = screens[0]
    assert screen.text(1).rstrip() == match.group(1)
    assert screen.text(2).rstrip() == name
    assert screen.text(4).rstrip() == STOPPED
    text = "".join(screen.text(row) for row in range(6, f2kboot.ROWS))
    assert said in text, f"{said!r} not on the screen:\n{text}"
    assert all(attribute == ATTRIBUTE for _, attribute in screen.cells), "every cell bright white on blue"


@pytest.mark.kernel
def test_the_stop_screen_in_graphics_mode(builder, log_path, boot_timeout):
    """A stop after the graphics mode is set: drawn on the framebuffer, blue, its text in white."""
    png = f2kboot.SCREENS / NAME / "stop.png"
    png.parent.mkdir(parents=True, exist_ok=True)
    png.unlink(missing_ok=True)
    log, reason = f2kboot.boot(
        builder(FEATURES),
        image="kernel",
        log_path=log_path,
        timeout=boot_timeout(f2kboot.CORPUS_TIMEOUT),
        done=stopped,
        kernel_options="stoptest=graphics",
        needs=[],
        observe=lambda socket: f2kboot.screendump(socket, png),
    )
    context = f"(stopped: {reason})\n{f2kboot.failure_context(log_path, log)}"
    match = stop_line(log)
    assert match is not None, f"no STOP line\n{context}"
    assert match.group(0) == ("STOP: 0x0000001E (0x80000003, 0x00000000, 0x00000000, 0x00000000)"
                              " KMODE_EXCEPTION_NOT_HANDLED"), context
    image = f2kboot.read_screen(png)
    width, height = f2kboot.SCREEN_SIZE
    for x, y in ((0, 0), (width - 1, 0), (0, height - 1), (width - 1, height - 1)):
        assert image.pixel(x, y) == BLUE, f"({x}, {y}) is not the stop screen's blue"
    below = [(x, y) for (x, y) in f2kboot.pixels_not(image, BLUE) if y >= TEXT_ROWS * CELL_HEIGHT]
    assert not below, f"{len(below)} pixels below the text rows are not blue, first {below[:5]}"
    for row in (1, 2, 4, 5):
        band = {image.pixel(x, y) for y in range(row * CELL_HEIGHT, (row + 1) * CELL_HEIGHT)
                for x in range(width)}
        assert band == {BLUE, WHITE}, f"text row {row}: {sorted(band)}"
    f2kboot.check_screens(NAME, SCREENS, ["stop.png"])
