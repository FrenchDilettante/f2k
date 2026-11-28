//! The boot console: the text screen the kernel shows while it boots, as Windows 2000's boot screen
//! (the boot video driver's InbvDisplayString).
//!
//! Screen-class lines ([`crate::klog!`]) are written on it from the boot's first line on, in a
//! build with a debug port or without one; under the `sos` kernel option ([`SOS`], Windows'
//! `/SOS`), the boot-progress lines marked `sos` too. The first line clears what the firmware and
//! the loader left on the screen; the lines follow one per row, a line longer than a row wrapped
//! onto the next, and the screen scrolls up once its last row is reached.
//!
//! The boot's first program takes the screen ([`take_over`]), as Windows 2000's boot screen gives
//! way to the logon desktop: the screen is cleared and shows the program's console (see
//! `crate::csr::take_screen`), and from then on the boot console draws nothing. Windows 2000 shows
//! no kernel message once its desktop is up: a crash's blue screen is the bugcheck's, and the
//! closing "safe to turn off" screen the shutdown's own. Nor does the boot console draw in a
//! graphics mode, where the text page is not on the screen.
//!
//! The console draws through the text screen's seam ([`TextScreen`] over its [`CellMemory`]), so a
//! framebuffer console behind the same seam gets the same lines.
//!
//! A line may come from anywhere: a fault, a panic, a driver's bring-up. Its lock names the
//! processor holding it; another processor's line waits for it, and a line on the processor that
//! holds it already (a fault or a panic raised while it drew) leaves the screen alone: the debug
//! port, when there is one, still carries it.

use core::cell::UnsafeCell;
use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rtl::console::screen::{Cell, DEFAULT_ATTRIBUTE};

use crate::hal::Io;
use crate::hw::vga::{CellMemory, TextScreen, COLUMNS, ROWS};

/// The kernel option that shows the boot's progress on the boot console, as Windows 2000's
/// `/SOS`: the lines marked `sos` ([`crate::klog!`]).
pub const SOS: &[u8] = b"sos";

/// The boot console's text, and where its next character goes.
pub struct Lines {
    /// Whether the screen was cleared for the first line.
    started: bool,
    row: usize,
    column: usize,
    /// Each row's characters, for the scroll to draw again one row up.
    rows: [[u8; COLUMNS]; ROWS],
}

impl Lines {
    pub const fn new() -> Self {
        Lines {
            started: false,
            row: 0,
            column: 0,
            rows: [[b' '; COLUMNS]; ROWS],
        }
    }

    /// Clear the screen, the cursor home: once, before the first line.
    pub fn start<M: CellMemory, P: Io>(&mut self, screen: &mut TextScreen<M, P>) {
        if !core::mem::replace(&mut self.started, true) {
            screen.clear(DEFAULT_ATTRIBUTE);
            screen.set_cursor(0, 0);
        }
    }

    /// Write one line, and move to the next row's start, the hardware cursor there.
    pub fn line<M: CellMemory, P: Io>(
        &mut self,
        screen: &mut TextScreen<M, P>,
        text: fmt::Arguments<'_>,
    ) {
        self.start(screen);
        let _ = fmt::write(
            &mut Writer {
                lines: self,
                screen,
            },
            text,
        );
        self.new_line(screen);
        screen.set_cursor(self.row, self.column);
    }

    /// One character at the cursor, wrapped onto the next row past the row's end.
    fn put<M: CellMemory, P: Io>(&mut self, screen: &mut TextScreen<M, P>, character: u8) {
        if self.column == COLUMNS {
            self.new_line(screen);
        }
        self.rows[self.row][self.column] = character;
        screen.put(self.row, self.column, cell(character));
        self.column += 1;
    }

    /// The next row's start; past the last row, every row moves up one, the last one blank.
    fn new_line<M: CellMemory, P: Io>(&mut self, screen: &mut TextScreen<M, P>) {
        self.column = 0;
        if self.row + 1 < ROWS {
            self.row += 1;
            return;
        }
        self.rows.copy_within(1.., 0);
        self.rows[ROWS - 1] = [b' '; COLUMNS];
        for (row, characters) in self.rows.iter().enumerate() {
            screen.put_row(row, &characters.map(cell));
        }
    }
}

/// A character in the boot console's colours: the console's default, light grey on black.
const fn cell(character: u8) -> Cell {
    Cell {
        character,
        attribute: DEFAULT_ATTRIBUTE,
    }
}

/// A character as the text screen's code page (437) has it: ASCII as itself, the accented letters
/// the kernel's lines use (the banner's "Fenêtre") as 437's, a line end's control characters as
/// none, anything else as `?`.
pub fn code_page_437(character: char) -> Option<u8> {
    Some(match character {
        ' '..='~' => character as u8,
        '\t' => b' ',
        '\r' => return None,
        'é' => 0x82,
        'â' => 0x83,
        'à' => 0x85,
        'ç' => 0x87,
        'ê' => 0x88,
        'è' => 0x8A,
        'ô' => 0x93,
        _ => b'?',
    })
}

/// The formatter's view of a line on its way to the screen.
struct Writer<'a, M: CellMemory, P: Io> {
    lines: &'a mut Lines,
    screen: &'a mut TextScreen<M, P>,
}

impl<M: CellMemory, P: Io> fmt::Write for Writer<'_, M, P> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for character in text.chars() {
            if character == '\n' {
                self.lines.new_line(self.screen);
            } else if let Some(byte) = code_page_437(character) {
                self.lines.put(self.screen, byte);
            }
        }
        Ok(())
    }
}

/// The boot console: its lines behind a lock that names its holding processor, and whether a
/// program has taken the screen.
pub struct BootConsole {
    /// [`FREE`], or the holding processor ([`holder`]).
    holder: AtomicUsize,
    taken: AtomicBool,
    lines: UnsafeCell<Lines>,
}

// SAFETY: the lines are reached only by the holder of the lock ([`BootConsole::locked`]), one
// processor at a time.
unsafe impl Sync for BootConsole {}

/// The lock word of a free lock.
const FREE: usize = 0;

/// The running processor as the lock word names it: its control region's address with the low bit
/// set (never [`FREE`]), as `crate::sync::spin` names a spin lock's holder.
fn holder() -> usize {
    core::ptr::from_ref(crate::pcr::pcr()) as usize | 1
}

impl BootConsole {
    pub const fn new() -> Self {
        BootConsole {
            holder: AtomicUsize::new(FREE),
            taken: AtomicBool::new(false),
            lines: UnsafeCell::new(Lines::new()),
        }
    }

    /// `f` on the lines, the lock held: after another processor's hold, if one holds it; none,
    /// without `f`, when this processor holds it already.
    fn locked<R>(&self, f: impl FnOnce(&mut Lines) -> R) -> Option<R> {
        let here = holder();
        loop {
            match self.holder.compare_exchange_weak(
                FREE,
                here,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(held) if held == here => return None,
                Err(_) => core::hint::spin_loop(),
            }
        }
        // SAFETY: the exchange made this processor the lock's holder, and only the holder reaches
        // the lines; the reference ends before the free below.
        let result = f(unsafe { &mut *self.lines.get() });
        self.holder.store(FREE, Ordering::Release);
        Some(result)
    }

    /// Clear the screen for the lines to come, if no line has yet and no program has taken it.
    pub fn start<M: CellMemory, P: Io>(&self, screen: impl FnOnce() -> TextScreen<M, P>) {
        self.locked(|lines| {
            if !self.taken.load(Ordering::Relaxed) {
                lines.start(&mut screen());
            }
        });
    }

    /// Write one line, unless a program has taken the screen.
    pub fn line<M: CellMemory, P: Io>(
        &self,
        screen: impl FnOnce() -> TextScreen<M, P>,
        text: fmt::Arguments<'_>,
    ) {
        if self.taken.load(Ordering::Acquire) {
            return;
        }
        self.locked(|lines| {
            if !self.taken.load(Ordering::Relaxed) {
                lines.line(&mut screen(), text);
            }
        });
    }

    /// A program takes the screen: `show` draws its own on it (once, the first time), and the boot
    /// console draws nothing from here on. A line drawing on another processor ends first.
    pub fn take_over(&self, show: impl FnOnce()) {
        if self.taken.load(Ordering::Acquire) {
            return;
        }
        self.locked(|_| {
            if !self.taken.swap(true, Ordering::AcqRel) {
                show();
            }
        });
    }

    /// Whether a program has taken the screen.
    pub fn taken(&self) -> bool {
        self.taken.load(Ordering::Acquire)
    }
}

/// The machine's boot console.
#[cfg(target_arch = "x86")]
static CONSOLE: BootConsole = BootConsole::new();

/// The machine's text screen, or none while a graphics mode hides it.
#[cfg(target_arch = "x86")]
fn text_screen() -> Option<TextScreen<crate::hw::vga::VgaMemory, crate::hal::Ports>> {
    use crate::hal::{Hal, PLATFORM};
    (!PLATFORM.graphics_mode_set()).then(crate::hw::vga::screen)
}

/// The console subsystem's start: the screen cleared for the boot's lines, if none has cleared it
/// yet (whatever the firmware and the loader left on it goes).
#[cfg(target_arch = "x86")]
pub fn start() {
    if let Some(screen) = text_screen() {
        CONSOLE.start(|| screen);
    }
}

/// A line on the boot console, while it has the screen.
#[cfg(target_arch = "x86")]
pub fn line(text: fmt::Arguments<'_>) {
    if CONSOLE.taken() {
        return;
    }
    if let Some(screen) = text_screen() {
        CONSOLE.line(|| screen, text);
    }
}

/// Host builds have no screen.
#[cfg(not(target_arch = "x86"))]
pub fn line(text: fmt::Arguments<'_>) {
    let _ = text;
}

/// The boot's first program takes the screen from the boot console: the console server shows the
/// program's console on it, the boot's lines cleared. Once: the later programs share the console.
#[cfg(target_arch = "x86")]
pub fn take_over() {
    CONSOLE.take_over(|| {
        if let Some(mut screen) = text_screen() {
            crate::csr::take_screen(&mut screen);
        }
    });
}

/// Whether the kernel command line says [`SOS`]: never before the boot captures it (the memory
/// subsystem's start), so a line marked `sos` before then shows on the debug port alone.
#[cfg(target_arch = "x86")]
pub fn sos() -> bool {
    use crate::boot::cmdline::{captured, kernel_command_line, kernel_option};
    captured() && kernel_option(kernel_command_line(), SOS)
}

/// Host builds have no command line.
#[cfg(not(target_arch = "x86"))]
pub fn sos() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::string::String;
    use std::vec::Vec;

    use super::*;
    use crate::hw::vga::fakes::{Memory, Ports};

    /// A screen whose every cell holds the firmware's leftover `A` in yellow on blue.
    fn screen() -> TextScreen<Memory, Ports> {
        crate::hw::vga::fakes::screen(0x1E41)
    }

    /// Row `row`'s characters, as text.
    fn text(screen: &mut TextScreen<Memory, Ports>, row: usize) -> String {
        let (memory, _) = screen.parts();
        memory.0[row * COLUMNS..(row + 1) * COLUMNS]
            .iter()
            .map(|&word| char::from(word as u8))
            .collect()
    }

    /// The last cursor location the CRT controller was given.
    fn cursor(screen: &mut TextScreen<Memory, Ports>) -> usize {
        let (_, ports) = screen.parts();
        let data: Vec<u8> = ports
            .0
            .iter()
            .filter(|(port, _)| *port == 0x3D5)
            .map(|&(_, byte)| byte)
            .collect();
        let last = &data[data.len() - 2..];
        usize::from(last[0]) << 8 | usize::from(last[1])
    }

    /// The first line clears the screen's leftovers and lands on row 0; the next on row 1; the
    /// cursor waits at the row after.
    #[test]
    fn lines_land_row_by_row_on_a_cleared_screen() {
        let mut screen = screen();
        let mut lines = Lines::new();
        lines.line(&mut screen, format_args!("F2K Booted Successfully"));
        lines.line(&mut screen, format_args!("frame database: {} frames", 16));
        assert_eq!(text(&mut screen, 0).trim_end(), "F2K Booted Successfully");
        assert_eq!(text(&mut screen, 1).trim_end(), "frame database: 16 frames");
        assert!((2..ROWS).all(|row| text(&mut screen, row).trim_end().is_empty()));
        let (memory, _) = screen.parts();
        assert!(memory
            .0
            .iter()
            .all(|&word| word >> 8 == u16::from(DEFAULT_ATTRIBUTE)));
        assert_eq!(cursor(&mut screen), 2 * COLUMNS);
    }

    /// A line longer than a row goes on onto the next; the banner's ê is code page 437's.
    #[test]
    fn a_long_line_wraps_and_accents_are_the_code_page_s() {
        let mut screen = screen();
        let mut lines = Lines::new();
        let long: String = core::iter::repeat('x').take(COLUMNS + 3).collect();
        lines.line(&mut screen, format_args!("{long}"));
        lines.line(&mut screen, format_args!("Fenêtre\r\n2000"));
        assert_eq!(text(&mut screen, 0), "x".repeat(COLUMNS));
        assert_eq!(text(&mut screen, 1).trim_end(), "xxx");
        let row: Vec<u8> = text(&mut screen, 2).chars().map(|c| c as u8).collect();
        assert_eq!(row[..7], *b"Fen\x88tre");
        assert_eq!(text(&mut screen, 3).trim_end(), "2000");
    }

    /// Past the last row the screen scrolls: the first line goes, the others move up one.
    #[test]
    fn a_full_screen_scrolls() {
        let mut screen = screen();
        let mut lines = Lines::new();
        for line in 0..ROWS {
            lines.line(&mut screen, format_args!("line {line}"));
        }
        assert_eq!(text(&mut screen, 0).trim_end(), "line 1");
        assert_eq!(
            text(&mut screen, ROWS - 2).trim_end(),
            std::format!("line {}", ROWS - 1)
        );
        assert!(text(&mut screen, ROWS - 1).trim_end().is_empty());
        assert_eq!(cursor(&mut screen), (ROWS - 1) * COLUMNS);
    }

    /// Once a program has taken the screen, its show runs once and no line draws again.
    #[test]
    fn a_taken_screen_takes_no_line() {
        let console = BootConsole::new();
        console.line(screen, format_args!("boot"));
        let mut shows = 0;
        console.take_over(|| shows += 1);
        console.take_over(|| shows += 1);
        assert_eq!(shows, 1);
        assert!(console.taken());
        let unreached = || -> TextScreen<Memory, Ports> { panic!("no screen is reached") };
        console.line(unreached, format_args!("late"));
        console.start(unreached);
    }

    /// A line raised on the processor that holds the lock already (a fault while it drew) leaves
    /// the screen alone rather than wait for itself.
    #[test]
    fn a_line_inside_a_line_leaves_the_screen_alone() {
        let console = BootConsole::new();
        let inner = console.locked(|_| console.locked(|_| ()));
        assert_eq!(inner, Some(None));
        assert_eq!(console.locked(|_| 7), Some(7), "the lock is free again");
    }
}
