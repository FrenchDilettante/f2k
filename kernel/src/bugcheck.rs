//! The stop screen: Windows 2000's KeBugCheckEx, the one way the kernel stops on an error it cannot
//! recover from.
//!
//! [`bugcheck`] (and [`bugcheck_with`], which adds a line saying what happened) masks interrupts,
//! leaves room for the other processors' freeze, and draws the stop screen in whatever mode the
//! display is in: the VGA text page in text mode, or the same character cells drawn with the
//! kernel's 8x16 font on the framebuffer once a graphics mode is set
//! ([`crate::hw::vbe::cells::FramebufferCells`]). Then it halts. The screen is bright white on blue
//! and says, from its second row:
//!
//! ```text
//! STOP: 0x0000007B (0x00000000, 0xC000000E, 0x00000000, 0x00000000)
//! INACCESSIBLE_BOOT_DEVICE
//!
//! F2K stopped after an error it cannot recover from. Restart the machine.
//! The boot volume is missing or could not be mounted.
//!
//! kernel32.dll not read: no boot volume
//! ```
//!
//! The stop code, its name and its four parameters are Windows 2000's (bugcodes.h); the two
//! sentences are F2K's own; the last part, when there is one, is the caller's line. It works with
//! or without the debug port: real machines have no COM port, so the screen is where a stop is
//! seen. With the `debugport` feature the STOP line also goes to COM1, after whatever the path
//! printed there before (`CPU EXCEPTION:` and its dump, `KERNEL PANIC:`), byte for byte as before.
//!
//! The paths and their codes:
//!
//! | Path | Code |
//! | --- | --- |
//! | A kernel-mode CPU exception ([`kernel_exception`]) | 0x1E KMODE_EXCEPTION_NOT_HANDLED, the exception's status first; a page fault on a kernel address 0x50 PAGE_FAULT_IN_NONPAGED_AREA; a double fault, and the traps Windows 2000 never dispatches from kernel mode, 0x7F UNEXPECTED_KERNEL_MODE_TRAP with the vector |
//! | A kernel panic, a kernel thread's routine returning (a kernel bug) | 0x1E with STATUS_BREAKPOINT: what a free build of Windows 2000 shows for an assertion (a breakpoint) with no debugger attached |
//! | An interrupt on a vector nothing is connected to | 0x7F with the vector: a trap the kernel does not expect |
//! | A processor without FXSAVE | 0x5D UNSUPPORTED_PROCESSOR |
//! | A kernel some other loader started | 0x31 PHASE0_INITIALIZATION_FAILED |
//! | kernel32.dll unreadable, or without its start thunk | 0x6B PROCESS1_INITIALIZATION_FAILED |
//! | The boot's program refused (its command line, its image) | 0x6F SESSION3_INITIALIZATION_FAILED |
//! | A registered subsystem process ended | 0xC000021A STATUS_SYSTEM_PROCESS_TERMINATED |
//! | No boot volume, or a refused one | 0x7B INACCESSIBLE_BOOT_DEVICE |
//! | The frame database's page lists found corrupt ([`frames_hold`]) | 0x4E PFN_LIST_CORRUPT |

use core::fmt;
use core::fmt::Write as _;

use rtl::console::screen::Cell;

use crate::hal::Io;
use crate::hw::vga::{CellMemory, TextScreen, COLUMNS, ROWS};

/// A stop code: Windows 2000's number and symbolic name, and F2K's own sentence for its cause.
#[derive(Debug, PartialEq, Eq)]
pub struct StopCode {
    pub code: u32,
    pub name: &'static str,
    pub cause: &'static str,
}

/// The stop codes the kernel stops with, each `NAME = number, "cause"`.
macro_rules! stop_codes {
    ($($name:ident = $code:literal, $cause:literal;)*) => {
        $(
            pub const $name: StopCode = StopCode {
                code: $code,
                name: stringify!($name),
                cause: $cause,
            };
        )*
    };
}

stop_codes! {
    KMODE_EXCEPTION_NOT_HANDLED = 0x1E, "Kernel code raised an exception that nothing handled.";
    PHASE0_INITIALIZATION_FAILED = 0x31, "The kernel was not started the way it expects.";
    PFN_LIST_CORRUPT = 0x4E, "The lists of free physical memory are damaged.";
    PAGE_FAULT_IN_NONPAGED_AREA = 0x50, "Kernel code touched a kernel address with nothing behind it.";
    UNSUPPORTED_PROCESSOR = 0x5D, "This processor lacks a feature F2K needs.";
    PROCESS1_INITIALIZATION_FAILED = 0x6B, "The files every program starts from could not be loaded.";
    SESSION3_INITIALIZATION_FAILED = 0x6F, "The program the boot runs could not be started.";
    SESSION5_INITIALIZATION_FAILED = 0x71, "The session manager ended.";
    SYSTEM_PROCESS_TERMINATED = 0xC000_021A, "A required subsystem process ended.";
    INACCESSIBLE_BOOT_DEVICE = 0x7B, "The boot volume is missing or could not be mounted.";
    UNEXPECTED_KERNEL_MODE_TRAP = 0x7F, "The processor raised a trap the kernel does not expect.";
}

/// What every stop screen says first.
pub const STOPPED: &str = "F2K stopped after an error it cannot recover from. Restart the machine.";

/// The stop screen's colours: bright white on blue.
pub const ATTRIBUTE: u16 = 0x1F;

/// The status a breakpoint raises: the first parameter of a panic's stop.
pub const STATUS_BREAKPOINT: u32 = rtl::status::STATUS_BREAKPOINT;

/// Stop with `code` and its four parameters. Never returns.
pub fn bugcheck(code: StopCode, p1: u32, p2: u32, p3: u32, p4: u32) -> ! {
    stop(&code, [p1, p2, p3, p4], None)
}

/// Stop with `code` and its four parameters, `said` on the screen below the explanation: what
/// happened, in the kernel's words. Never returns.
pub fn bugcheck_with(
    code: StopCode,
    p1: u32,
    p2: u32,
    p3: u32,
    p4: u32,
    said: fmt::Arguments<'_>,
) -> ! {
    stop(&code, [p1, p2, p3, p4], Some(said))
}

/// Log a line and stop on it: `stop!(CODE, [p1, p2, p3, p4], "tag", "format", args…)`. The line
/// goes to the debug port as a debug-class [`crate::klog!`] line (`raw` before the format for one
/// without the `F2K: ` prefix), and on the stop screen as what happened ([`bugcheck_with`]).
#[macro_export]
macro_rules! stop {
    ($code:ident, [$p1:expr, $p2:expr, $p3:expr, $p4:expr], $tag:literal, raw, $($text:tt)+) => {{
        $crate::klog!(Debug, $tag, raw, $($text)+);
        $crate::bugcheck::bugcheck_with(
            $crate::bugcheck::$code, $p1, $p2, $p3, $p4, format_args!($($text)+),
        )
    }};
    ($code:ident, [$p1:expr, $p2:expr, $p3:expr, $p4:expr], $tag:literal, $($text:tt)+) => {{
        $crate::klog!(Debug, $tag, $($text)+);
        $crate::bugcheck::bugcheck_with(
            $crate::bugcheck::$code, $p1, $p2, $p3, $p4, format_args!($($text)+),
        )
    }};
}

/// The STOP line, as the screen and the debug port show it:
/// `STOP: 0x0000007B (0x00000000, 0xC000000E, 0x00000000, 0x00000000)`.
pub struct StopLine(pub u32, pub [u32; 4]);

impl fmt::Display for StopLine {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let StopLine(code, [p1, p2, p3, p4]) = *self;
        write!(
            out,
            "STOP: {code:#010X} ({p1:#010X}, {p2:#010X}, {p3:#010X}, {p4:#010X})"
        )
    }
}

/// The stop and the parameters of a CPU exception raised in kernel mode, outside any fault the
/// kernel resolves: a page fault on a kernel address is 0x50 (the address, whether it was a write,
/// the faulting instruction); a double fault, and the traps Windows 2000 takes as unexpected in
/// kernel mode (the coprocessor's, the task state segment's, a segment not present, the stack
/// segment's, the machine check, anything past the architecture's own), 0x7F with the vector;
/// every other one 0x1E: the exception code a user-mode trap raises, the faulting instruction, and
/// for an access violation by a page fault whether it was a write and the address, as the
/// exception record's parameters.
pub fn exception_stop(vector: u32, error_code: u32, eip: u32, cr2: u32) -> (StopCode, [u32; 4]) {
    let write = u32::from(error_code & 0b10 != 0);
    match vector {
        14 if cr2 >= crate::mem::paging::KERNEL_BASE => {
            (PAGE_FAULT_IN_NONPAGED_AREA, [cr2, write, eip, 0])
        }
        14 => (
            KMODE_EXCEPTION_NOT_HANDLED,
            [rtl::status::STATUS_ACCESS_VIOLATION, eip, write, cr2],
        ),
        0..=6 | 13 | 16 | 17 | 19 => {
            let status = crate::process::exit::fault_status(vector, false);
            (KMODE_EXCEPTION_NOT_HANDLED, [status, eip, 0, 0])
        }
        _ => (UNEXPECTED_KERNEL_MODE_TRAP, [vector, 0, 0, 0]),
    }
}

/// The frame database's structure audit's verdict: true when it holds; a corrupt page list stops
/// the machine, PFN_LIST_CORRUPT. A list's own damage is the first parameter 1 (a list head), the
/// list's state second; a frame's, 0x99 (a frame is corrupt), the frame second.
pub fn frames_hold(audit: Result<(), crate::mem::frame::AuditError>) -> bool {
    use crate::mem::frame::AuditError as E;
    let Err(error) = audit else {
        return true;
    };
    let params = match error {
        E::FrameOutOfRange { frame } | E::StateMismatch { frame } => [0x99, frame.get(), 0, 0],
        E::ChainDoesNotTerminate { state }
        | E::TotalMismatch { state }
        | E::HeadTailMismatch { state }
        | E::PrevLinkMismatch { state }
        | E::BucketHeadMismatch { state }
        | E::ColorChainMismatch { state } => [1, state as u32, 0, 0],
        E::AvailableMismatch | E::TallyMismatch => [1, 0, 0, 0],
    };
    let [p1, p2, p3, p4] = params;
    crate::stop!(
        PFN_LIST_CORRUPT,
        [p1, p2, p3, p4],
        "mm",
        "frame database audit: {error:?}"
    )
}

/// The stop screen's text: [`ROWS`] rows of [`COLUMNS`] characters (code page 437's), filled from
/// the top, a line longer than a row going on onto the next; what does not fit is left off.
pub struct Page {
    rows: [[u8; COLUMNS]; ROWS],
    row: usize,
    column: usize,
}

impl Page {
    /// The stop screen for `code` and `params`, `said` below the explanation when there is one.
    pub fn new(code: &StopCode, params: [u32; 4], said: Option<fmt::Arguments<'_>>) -> Page {
        let mut page = Page {
            rows: [[b' '; COLUMNS]; ROWS],
            row: 1,
            column: 0,
        };
        let _ = write!(
            page,
            "{}\n{}\n\n{STOPPED}\n{}\n",
            StopLine(code.code, params),
            code.name,
            code.cause
        );
        if let Some(said) = said {
            let _ = write!(page, "\n{said}");
        }
        page
    }

    /// Row `row`'s characters (the host's look at a page).
    #[cfg(not(target_arch = "x86"))]
    pub fn row(&self, row: usize) -> &[u8; COLUMNS] {
        &self.rows[row]
    }

    /// Draw the page on `screen`, every cell in the stop screen's colours.
    pub fn draw<M: CellMemory, P: Io>(&self, screen: &mut TextScreen<M, P>) {
        for (row, characters) in self.rows.iter().enumerate() {
            screen.put_row(
                row,
                &characters.map(|character| Cell {
                    character,
                    attribute: ATTRIBUTE,
                }),
            );
        }
    }

    /// The next row's start.
    fn new_line(&mut self) {
        self.row += 1;
        self.column = 0;
    }
}

impl fmt::Write for Page {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for character in text.chars() {
            if character == '\n' {
                self.new_line();
                continue;
            }
            let Some(byte) = crate::bootcon::code_page_437(character) else {
                continue;
            };
            if self.column == COLUMNS {
                self.new_line();
            }
            if self.row < ROWS {
                self.rows[self.row][self.column] = byte;
                self.column += 1;
            }
        }
        Ok(())
    }
}

/// The stop: interrupts masked, the other processors frozen, the screen drawn, the STOP line on the
/// debug port, the processor halted. A stop raised while one is under way (a fault while the
/// screen is drawn) halts at once, leaving the first stop's screen as far as it got.
#[cfg(target_arch = "x86")]
fn stop(code: &StopCode, params: [u32; 4], said: Option<fmt::Arguments<'_>>) -> ! {
    use core::sync::atomic::{AtomicBool, Ordering};
    static STOPPING: AtomicBool = AtomicBool::new(false);
    crate::pcr::pcr().mask_interrupts();
    if STOPPING.swap(true, Ordering::AcqRel) {
        crate::halt()
    }
    freeze_other_processors();
    show(&Page::new(code, params, said));
    // Once the screen is drawn: the line tells the debug port's reader the screen shows the stop.
    crate::klog!(
        Debug,
        "bugcheck",
        raw,
        "{} {}",
        StopLine(code.code, params),
        code.name
    );
    crate::halt()
}

/// The host build has no machine to stop.
#[cfg(not(target_arch = "x86"))]
fn stop(code: &StopCode, params: [u32; 4], said: Option<fmt::Arguments<'_>>) -> ! {
    let page = Page::new(code, params, said);
    panic!("{}", core::str::from_utf8(page.row(1)).unwrap_or("STOP"))
}

/// The other processors stop where they are before the screen is drawn, as KeBugCheckEx freezes
/// them: nothing else draws, nothing else runs. The SMP work sends the freeze from here.
#[cfg(target_arch = "x86")]
fn freeze_other_processors() {}

/// Draw `page` in the display's mode: on the framebuffer once a graphics mode is set, the whole
/// screen blue and the cells from its top left; otherwise on the text page, its cursor off. The
/// screen's other users (the boot console, the console server, win32k) are not waited for: the
/// stop draws over whatever they left.
#[cfg(target_arch = "x86")]
fn show(page: &Page) {
    use crate::hal::{Hal, PLATFORM};
    use crate::hw::vbe::cells::{FramebufferCells, PALETTE};
    if PLATFORM.graphics_mode_set() {
        crate::hw::vbe::with_framebuffer(|framebuffer| {
            framebuffer.clear(PALETTE[usize::from(ATTRIBUTE >> 4)]);
            let cells = FramebufferCells(framebuffer);
            page.draw(&mut TextScreen::new(cells, crate::hal::Ports));
        });
    } else {
        let mut screen = crate::hw::vga::screen();
        page.draw(&mut screen);
        screen.hide_cursor();
    }
}

/// A kernel-mode CPU exception nothing resolved ([`exception_stop`]): stop, the exception on the
/// screen.
#[cfg(target_arch = "x86")]
pub fn kernel_exception(vector: u32, name: &str, error_code: u32, eip: u32, cr2: u32) -> ! {
    let (code, [p1, p2, p3, p4]) = exception_stop(vector, error_code, eip, cr2);
    bugcheck_with(
        code,
        p1,
        p2,
        p3,
        p4,
        format_args!(
            "CPU exception: vector {vector} ({name}), error code {error_code:#010x}, \
             EIP {eip:#010x}, CR2 {cr2:#010x}"
        ),
    )
}

/// kernel32.dll, which every program starts from, is not to be had: PROCESS1_INITIALIZATION_FAILED,
/// `status` first, `said` on the debug port and the screen.
#[cfg(target_arch = "x86")]
pub fn process1_failed(status: u32, said: fmt::Arguments<'_>) -> ! {
    crate::stop!(
        PROCESS1_INITIALIZATION_FAILED,
        [status, 0, 0, 0],
        "loader",
        "{said}"
    )
}

/// An interrupt arrived on `vector`, which nothing is connected to: UNEXPECTED_KERNEL_MODE_TRAP
/// with the vector, as an unexpected trap's.
#[cfg(target_arch = "x86")]
pub fn unexpected_interrupt(vector: u8) -> ! {
    bugcheck(UNEXPECTED_KERNEL_MODE_TRAP, u32::from(vector), 0, 0, 0)
}

/// The boot volume is not there to read the system's files from: INACCESSIBLE_BOOT_DEVICE, the
/// second parameter why (none mounted: STATUS_NO_SUCH_DEVICE; the volume refused:
/// STATUS_UNRECOGNIZED_VOLUME), `said` on the debug port and the screen.
#[cfg(target_arch = "x86")]
pub fn inaccessible_boot_device(said: fmt::Arguments<'_>) -> ! {
    let status = match crate::fs::fat32::volume::boot_mount() {
        Some(Err(_)) => rtl::status::STATUS_UNRECOGNIZED_VOLUME,
        _ => rtl::status::STATUS_NO_SUCH_DEVICE,
    };
    crate::stop!(
        INACCESSIBLE_BOOT_DEVICE,
        [0, status, 0, 0],
        "loader",
        "{said}"
    )
}

#[cfg(test)]
mod tests {
    use std::string::String;

    use super::*;
    use crate::hw::vga::fakes::{Memory, Ports};

    fn text(page: &Page, row: usize) -> String {
        String::from_utf8_lossy(page.row(row)).trim_end().into()
    }

    /// The STOP line is Windows 2000's: the code and four parameters, eight hex digits each.
    #[test]
    fn the_stop_line_is_windows_format() {
        let line = std::format!("{}", StopLine(0x7B, [0xF201_B84C, 0xC000_0034, 0, 0]));
        assert_eq!(
            line,
            "STOP: 0x0000007B (0xF201B84C, 0xC0000034, 0x00000000, 0x00000000)"
        );
    }

    /// The screen: the STOP line on row 1, the name below, the two sentences after a blank row,
    /// then what happened, wrapped at the row's end; every cell bright white on blue.
    #[test]
    fn the_page_shows_the_code_the_name_the_explanation_and_the_line() {
        let long = "x".repeat(COLUMNS + 2);
        let page = Page::new(
            &INACCESSIBLE_BOOT_DEVICE,
            [0, 0xC000_000E, 0, 0],
            Some(format_args!("kernel32 not read\n{long}")),
        );
        assert_eq!(text(&page, 0), "");
        assert_eq!(
            text(&page, 1),
            "STOP: 0x0000007B (0x00000000, 0xC000000E, 0x00000000, 0x00000000)"
        );
        assert_eq!(text(&page, 2), "INACCESSIBLE_BOOT_DEVICE");
        assert_eq!(text(&page, 3), "");
        assert_eq!(text(&page, 4), STOPPED);
        assert_eq!(text(&page, 5), INACCESSIBLE_BOOT_DEVICE.cause);
        assert_eq!(text(&page, 7), "kernel32 not read");
        assert_eq!(text(&page, 8), "x".repeat(COLUMNS));
        assert_eq!(text(&page, 9), "xx");
        let mut screen = crate::hw::vga::fakes::screen(0x0741);
        page.draw(&mut screen);
        let (memory, _): (&mut Memory, &mut Ports) = screen.parts();
        assert!(memory.0.iter().all(|&word| word >> 8 == ATTRIBUTE));
        assert_eq!(memory.0[COLUMNS] as u8, b'S');
    }

    /// Text past the last row is left off, not wrapped onto the top.
    #[test]
    fn a_long_line_stops_at_the_last_row() {
        let many = "line\n".repeat(ROWS * 2);
        let page = Page::new(
            &PFN_LIST_CORRUPT,
            [1, 0, 0, 0],
            Some(format_args!("{many}")),
        );
        assert_eq!(text(&page, 1).get(..6), Some("STOP: "));
        assert_eq!(text(&page, ROWS - 1), "line");
    }

    /// Every sentence fits one row, and every name is Windows 2000's for its number.
    #[test]
    fn the_codes_are_windows_and_their_causes_fit_a_row() {
        let codes = [
            (KMODE_EXCEPTION_NOT_HANDLED, 0x1E),
            (PHASE0_INITIALIZATION_FAILED, 0x31),
            (PFN_LIST_CORRUPT, 0x4E),
            (PAGE_FAULT_IN_NONPAGED_AREA, 0x50),
            (UNSUPPORTED_PROCESSOR, 0x5D),
            (PROCESS1_INITIALIZATION_FAILED, 0x6B),
            (SESSION3_INITIALIZATION_FAILED, 0x6F),
            (SESSION5_INITIALIZATION_FAILED, 0x71),
            (INACCESSIBLE_BOOT_DEVICE, 0x7B),
            (UNEXPECTED_KERNEL_MODE_TRAP, 0x7F),
        ];
        for (code, number) in codes {
            assert_eq!(code.code, number, "{}", code.name);
            assert!(code.cause.len() <= COLUMNS, "{}", code.name);
        }
        assert!(STOPPED.len() <= COLUMNS);
    }

    /// A kernel page fault on a kernel address is 0x50; on a user address an access violation
    /// nothing handled; a double fault 0x7F with 8; #UD and #GP their exception codes.
    #[test]
    fn exceptions_map_to_windows_codes() {
        let eip = 0x8041_2345;
        assert_eq!(
            exception_stop(14, 0b10, eip, 0xCE80_0000),
            (PAGE_FAULT_IN_NONPAGED_AREA, [0xCE80_0000, 1, eip, 0])
        );
        assert_eq!(
            exception_stop(14, 0, eip, 0x10),
            (KMODE_EXCEPTION_NOT_HANDLED, [0xC000_0005, eip, 0, 0x10])
        );
        assert_eq!(
            exception_stop(8, 0, eip, 0),
            (UNEXPECTED_KERNEL_MODE_TRAP, [8, 0, 0, 0])
        );
        assert_eq!(
            exception_stop(6, 0, eip, 0),
            (KMODE_EXCEPTION_NOT_HANDLED, [0xC000_001D, eip, 0, 0])
        );
        assert_eq!(
            exception_stop(13, 0x38, eip, 0),
            (KMODE_EXCEPTION_NOT_HANDLED, [0xC000_0005, eip, 0, 0])
        );
        assert_eq!(
            exception_stop(0x33, 0, eip, 0).0,
            UNEXPECTED_KERNEL_MODE_TRAP
        );
    }

    /// A holding audit is true; a broken list stops the machine (the host's stop panics with the
    /// STOP line).
    #[test]
    fn a_corrupt_page_list_stops() {
        use crate::mem::frame::{AuditError, FrameState};
        assert!(frames_hold(Ok(())));
        let stopped = std::panic::catch_unwind(|| {
            frames_hold(Err(AuditError::TotalMismatch {
                state: FrameState::Free,
            }))
        });
        let message = stopped.unwrap_err();
        let message = message.downcast_ref::<String>().unwrap();
        assert!(
            message.starts_with("STOP: 0x0000004E (0x00000001, 0x00000002,"),
            "{message}"
        );
    }
}
