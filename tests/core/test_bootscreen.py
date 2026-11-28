"""boot screen - the boot console (kernel/src/bootcon.rs): the kernel's screen-class lines on the VGA
text screen while it boots, as Windows 2000's boot screen; under the `sos` kernel option (Windows'
`/SOS`) the boot's progress lines too; all of it gone once the first program's console takes the
screen.

Both boots start the base subsystems and the PCI scan (`needs`).

- A boot whose program is not on the volume halts at its load, before any program takes the screen:
  the screen shows the boot's screen-class lines (the boot line, the banner, the frame database
  and the load's refusal, each without the debug port's `F2K: ` prefix), from row 0, and none of
  the lines marked `sos`; with `sos`, those too (the PCI scan, the paging file, the subsystems).
- hello under `sos`: once it has run, the screen holds its line on row 0 and nothing else: the
  console took the screen, the boot's lines cleared.

The text page is read through QMP while QEMU still runs (`f2kboot.read_text_screen`).

    uv run pytest tests/core/test_bootscreen.py
"""
from __future__ import annotations

import re
from pathlib import Path

import pytest

import f2kboot

MISSING = "NOSUCH.EXE"
BANNER = "Fen\x88tre 2000 - Windows 2000 compatible OS in Rust"  # code page 437's ê
# The lines the screen shows (screen-class), in their order, as their COM1 text starts.
SCREEN_LINES = re.compile(r"F2K Booted Successfully$|Fen\S+tre 2000 |F2K: frame database: |F2K: image file ")
# The lines marked `sos` that this boot prints, as their COM1 text starts: the PCI scan's count (not
# its per-function lines, which are debug-class), the RAM disk, the paging file, the subsystems.
SOS_LINES = re.compile(r"F2K: pci: \d+ devices|F2K: ram disk: |F2K: paging file: |F2K: subsystems: ")
SOS_COUNT = 4


def refused(log: str) -> bool:
    return any("not loaded" in line for line in f2kboot.lines_of(log))


def boot_screen(builder, log_path: Path, timeout: float, *, cmdline: str, kernel_options: str,
                done) -> tuple[str, f2kboot.TextScreen]:
    """Boot with `cmdline` and `kernel_options` until `done`; the log and the whole text page."""
    screens: list[f2kboot.TextScreen] = []
    log, stopped = f2kboot.boot(
        builder([]),
        image="kernel",
        cmdline=cmdline,
        memory=f2kboot.RAM_MEMORY,
        log_path=log_path,
        timeout=timeout,
        done=done,
        kernel_options=kernel_options,
        needs=["pci"],
        observe=lambda socket: screens.append(f2kboot.read_text_screen(socket)),
    )
    if not screens:
        pytest.fail(f"the boot never got as far as its look (stopped: {stopped})\n"
                    f"{f2kboot.failure_context(log_path, log)}", pytrace=False)
    return log, screens[0]


def shown(text: str) -> str:
    """A COM1 line as the screen shows it: no `F2K: `, the banner's ê (UTF-8 on COM1, however the
    log decodes it) as code page 437's."""
    return re.sub(r"^Fen\S+tre", "Fen\x88tre", text.removeprefix("F2K: "))


def logged(log: str, *patterns: re.Pattern[str]) -> list[str]:
    """The log's lines one of `patterns` matches at their start, as the screen shows them."""
    return [shown(line) for line in f2kboot.lines_of(log) if any(p.match(line) for p in patterns)]


def page(screen: f2kboot.TextScreen) -> str:
    """The text page's rows end to end: a line the screen wrapped reads whole."""
    return "".join(screen.text(row) for row in range(f2kboot.ROWS))


@pytest.mark.kernel
@pytest.mark.parametrize("sos", [False, True], ids=["plain", "sos"])
def test_the_boot_console_shows_the_screen_lines(builder, log_path, boot_timeout, sos):
    """A boot halted at its program's load: the screen-class lines on the screen, row 0 first, in
    the log's order; the `sos` lines only under `sos`."""
    log, screen = boot_screen(builder, log_path, boot_timeout(f2kboot.CORPUS_TIMEOUT), cmdline=MISSING,
                              kernel_options="sos" if sos else "", done=refused)
    assert screen.text(0).rstrip() == "F2K Booted Successfully"
    assert screen.text(1).rstrip() == BANNER
    text = page(screen)
    expected = logged(log, SCREEN_LINES, SOS_LINES) if sos else logged(log, SCREEN_LINES)
    assert len(logged(log, SCREEN_LINES)) == 4, f"the log lacks a screen line\nlog: {log_path}"
    at = 0
    for line in expected:
        found = text.find(line, at)
        assert found >= 0, f"not on the screen (or out of order): {line!r}\nscreen:\n{text}"
        at = found + len(line)
    sos_lines = logged(log, SOS_LINES)
    assert len(sos_lines) == SOS_COUNT, f"the log lacks a sos line\nlog: {log_path}"
    for line in sos_lines:
        assert (line in text) == sos, f"{line!r}: on the screen {not sos}"
    assert all(screen.row(row) == [(ord(" "), 0x07)] * f2kboot.COLUMNS
               for row in range(f2kboot.ROWS) if not screen.text(row).strip()), "blank rows in light grey"


@pytest.mark.kernel
def test_the_first_program_takes_the_screen(builder, log_path, boot_timeout):
    """hello under `sos`: its line on row 0, every other row blank: the boot's lines are gone."""
    block = f2kboot.HELLO
    log, screen = boot_screen(builder, log_path, boot_timeout(f2kboot.CORPUS_TIMEOUT),
                              cmdline=block.command, kernel_options="sos", done=f2kboot.teardown_audited)
    mismatch = f2kboot.compare_block(block, log, [])
    assert mismatch is None, f"the serial log does not carry the block: {mismatch}\nlog: {log_path}"
    assert logged(log, SOS_LINES), "the boot printed its sos lines"
    assert screen.text(0).rstrip() == block.lines[0]
    blank = [row for row in range(1, f2kboot.ROWS) if screen.text(row).strip()]
    assert not blank, f"rows {blank} still show: {[screen.text(row).rstrip() for row in blank]}"
