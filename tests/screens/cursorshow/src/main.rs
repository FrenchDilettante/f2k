//! cursorshow.exe: a popup window over the whole screen, painted with a pattern (colored stripes
//! crossed by white lines), and the stock cursors shown on it one at a time, for
//! test_cursorshow.py to look at. Each key press takes the next step (src/lib.rs lays them out):
//! the cursor shown (ShowCursor(TRUE)) and put at the spot, then each stock cursor set there
//! (LoadCursorW, SetCursor); the arrow again and a rectangle drawn under it through a window DC;
//! the cursor moved away; a cursor of the program's own set there (CreateCursor); the cursor
//! hidden; the window closed, which ends the program with 0.
//!
//! The class has no cursor, so the default procedure's WM_SETCURSOR leaves the program's own.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicUsize, Ordering};

use common::TopLevel;
use cursorshow::*;
use exe::winuser::{WM_KEYDOWN, WM_PAINT, WS_POPUP, WS_VISIBLE};

exe::entry!(main);

/// The calls cursorshow makes, as user32 and gdi32 export them: the shared ones, and its own.
mod ffi {
    pub use common::ffi::*;

    // Handles and numbers only (see common::ffi), but for FillRect's rectangle.
    #[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        /// LoadCursorW with no module: `name` is an IDC_ id, never read as memory.
        pub safe fn LoadCursorW(instance: usize, name: usize) -> usize;
        pub safe fn SetCursor(cursor: usize) -> usize;
        pub safe fn ShowCursor(show: i32) -> i32;
        pub safe fn SetCursorPos(x: i32, y: i32) -> i32;
        pub safe fn GetDC(window: usize) -> usize;
        pub safe fn ReleaseDC(window: usize, dc: usize) -> i32;
        pub safe fn FillRect(dc: usize, rect: &Rect, brush: usize) -> i32;
        /// CreateCursor of 32 by 32: its two planes, 128 bytes each.
        pub safe fn CreateCursor(
            instance: usize,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            and: &[u8; 128],
            xor: &[u8; 128],
        ) -> usize;
    }
}

/// The key presses taken so far.
static STEPS: AtomicUsize = AtomicUsize::new(0);

/// `rect` filled with the solid color `color` through `dc`.
fn fill(dc: usize, (left, top, right, bottom): (i32, i32, i32, i32), color: u32) {
    let brush = ffi::CreateSolidBrush(color);
    let rect = ffi::Rect {
        left,
        top,
        right,
        bottom,
    };
    ffi::FillRect(dc, &rect, brush);
    ffi::DeleteObject(brush);
}

/// The pattern: the stripes, then the lines over them.
fn draw_pattern(dc: usize) {
    for index in 0..STRIPE_COUNT {
        let (rect, color) = stripe(index);
        fill(dc, rect, color);
    }
    for index in 0..LINE_COUNT {
        fill(dc, line(index), LINE_COLOR);
    }
}

/// A line on standard output (COM1 under the kernel option `redirected`).
fn say(args: core::fmt::Arguments) {
    let _ = exe::stdout().print(format_args!("{args}\r\n"));
}

/// The stock cursor `id`.
fn stock(id: u16) -> usize {
    ffi::LoadCursorW(0, usize::from(id))
}

/// The step `step` taken.
fn take(window: usize, step: Step) {
    match step {
        Step::Shape(index) => {
            if index == 0 {
                let count = ffi::ShowCursor(1);
                say(format_args!("ShowCursor(TRUE) = {count}"));
                ffi::SetCursorPos(SPOT.0, SPOT.1);
            }
            let (name, id) = CURSORS[index];
            let cursor = stock(id);
            ffi::SetCursor(cursor);
            say(format_args!("cursorshow: {name} {}", cursor != 0));
        }
        Step::Fill => {
            ffi::SetCursor(stock(CURSORS[0].1));
            let dc = ffi::GetDC(window);
            fill(dc, FILL, FILL_COLOR);
            ffi::ReleaseDC(window, dc);
            say(format_args!("{FILLED}"));
        }
        Step::Away => {
            ffi::SetCursorPos(AWAY.0, AWAY.1);
            say(format_args!("{MOVED}"));
        }
        Step::Own => {
            let (and, xor) = own_planes();
            let (x, y) = OWN_HOTSPOT;
            let cursor = ffi::CreateCursor(common::module(), x, y, 32, 32, &and, &xor);
            ffi::SetCursor(cursor);
            say(format_args!("{OWN} {}", cursor != 0));
        }
        Step::Hide => {
            let count = ffi::ShowCursor(0);
            say(format_args!("{HIDDEN} {count}"));
        }
        Step::Close => {
            ffi::DestroyWindow(window);
        }
    }
}

/// The window's procedure: the pattern painted; each key press the next step; the window's end
/// ends the loop.
extern "system" fn procedure(window: usize, message: u32, wparam: usize, lparam: isize) -> isize {
    match message {
        WM_PAINT => {
            common::paint(window, draw_pattern);
            0
        }
        WM_KEYDOWN => {
            take(window, step(STEPS.fetch_add(1, Ordering::Relaxed)));
            0
        }
        _ => common::procedure(window, message, wparam, lparam),
    }
}

fn main() -> u32 {
    let made = TopLevel {
        class: "CursorShow",
        title: "Cursors",
        procedure,
        background: 0,
        style: WS_POPUP | WS_VISIBLE,
        client: SCREEN,
        menu: 0,
    }
    .create();
    let Some(window) = made else {
        let _ = exe::stderr().print(format_args!("cursorshow: the window cannot be made\r\n"));
        return NO_WINDOW;
    };
    window.to_foreground();
    common::pump_ready(READY);
    0
}
