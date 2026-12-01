//! moveshow.exe: windows moved, sized, hidden, destroyed and minimized over the desktop and over
//! another window, for test_moveshow.py to look at what they leave behind.
//!
//! The windows, top-level each, made in this order (each made one above the ones before):
//!
//! - "Beneath": a caption and a fixed frame, its client area teal, at (40, 40), 280x200;
//! - "Moved": a caption, white, at (220, 140), 160x120, over Beneath's lower right and the desktop;
//! - "Sized": a caption, white, at (420, 40), 180x140, over the desktop;
//! - "Hidden": a bordered popup, white, at (60, 200), 120x100, over Beneath's bottom and the
//!   desktop;
//! - "Destroyed": a bordered popup, white, at (200, 330), 120x80, over the desktop;
//! - "Minimized": a caption with a minimize box, white, at (480, 340), 120x100, over the desktop;
//! - "Above": a bordered popup, maroon, at (330, 120), 60x60, over Moved's top right.
//!
//! Once they have painted and the queue is idle, the program changes them, through the calls a
//! program makes: MoveWindow(Moved, 300, 200, 160, 120, TRUE) (a move: its bits copied, what it
//! left given to Beneath and the desktop, the part under Above left alone), MoveWindow(Sized, 440,
//! 60, 120, 80, TRUE) (a move and a size), ShowWindow(Hidden, SW_HIDE), DestroyWindow(Destroyed),
//! ShowWindow(Minimized, SW_MINIMIZE); then Above is made the foreground window. Once the queue is
//! idle again it prints `moveshow: ready`. A WM_CLOSE (Alt+F4) ends it with 0.

#![no_std]
#![no_main]

use common::Wide;
use exe::winuser::{
    COLOR_WINDOW,
    WM_CLOSE,
    WS_BORDER,
    WS_CAPTION,
    WS_POPUP,
    WS_SYSMENU,
    WS_VISIBLE,
};

exe::entry!(main);

/// The calls moveshow makes, as user32 and gdi32 export them: the shared ones, and its own.
mod ffi {
    pub use common::ffi::*;

    // Handles and numbers only (see common::ffi).
    #[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        pub safe fn MoveWindow(
            window: usize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            repaint: i32,
        ) -> i32;
        pub safe fn ShowWindow(window: usize, command: i32) -> i32;
    }
}

/// WS_MINIMIZEBOX.
const WS_MINIMIZEBOX: u32 = 0x0002_0000;
/// ShowWindow's commands.
const SW_HIDE: i32 = 0;
const SW_MINIMIZE: i32 = 6;
/// The brushes' colors (COLORREFs: 0x00BBGGRR): teal and maroon.
const TEAL: u32 = 0x0080_8000;
const MAROON: u32 = 0x0000_0080;
/// A captioned window's styles: a caption with its system menu, a fixed frame.
const CAPTIONED: u32 = WS_CAPTION | WS_SYSMENU | WS_VISIBLE;
/// A bordered popup's.
const BORDERED: u32 = WS_POPUP | WS_BORDER | WS_VISIBLE;

/// The line printed once the windows have changed and the queue is idle.
const READY: &str = "moveshow: ready";
/// The exit code when a window cannot be made.
const NO_WINDOW: u32 = 1;

/// The windows' procedure: WM_CLOSE ends the program; the rest is DefWindowProcW's (DestroyWindow
/// of one of them ends nothing).
extern "system" fn procedure(window: usize, message: u32, wparam: usize, lparam: isize) -> isize {
    if message == WM_CLOSE {
        ffi::PostQuitMessage(0);
        return 0;
    }
    // SAFETY: the message as the window manager handed it over.
    unsafe { ffi::DefWindowProcW(window, message, wparam, lparam) }
}

/// The class `name` registered with the background brush `background` (a brush, or a COLOR_* + 1);
/// false when it cannot be.
fn register(name: &Wide, background: usize) -> bool {
    let class = ffi::WndClassW {
        style: 0,
        proc: procedure,
        class_extra: 0,
        window_extra: 0,
        instance: common::module(),
        icon: 0,
        cursor: 0,
        background,
        menu_name: core::ptr::null(),
        class_name: name.as_ptr(),
    };
    // SAFETY: the class's structure and its name, which live for the call.
    unsafe { ffi::RegisterClassW(&raw const class) != 0 }
}

/// A window of the class `class` titled `title`, with `style`, at (`x`, `y`), `cx` by `cy`; 0
/// when it cannot be made.
fn window(class: &Wide, title: &str, style: u32, (x, y, cx, cy): (i32, i32, i32, i32)) -> usize {
    let title = Wide::of(title);
    // SAFETY: the class's name and the title, which live for the call; no creation data.
    unsafe {
        ffi::CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            cx,
            cy,
            0,
            0,
            common::module(),
            0,
        )
    }
}

fn main() -> u32 {
    let teal = Wide::of("MoveShowTeal");
    let white = Wide::of("MoveShowWhite");
    let maroon = Wide::of("MoveShowMaroon");
    let registered = register(&teal, ffi::CreateSolidBrush(TEAL))
        && register(&white, COLOR_WINDOW + 1)
        && register(&maroon, ffi::CreateSolidBrush(MAROON));
    let made = [
        window(&teal, "Beneath", CAPTIONED, (40, 40, 280, 200)),
        window(&white, "Moved", CAPTIONED, (220, 140, 160, 120)),
        window(&white, "Sized", CAPTIONED, (420, 40, 180, 140)),
        window(&white, "", BORDERED, (60, 200, 120, 100)),
        window(&white, "", BORDERED, (200, 330, 120, 80)),
        window(
            &white,
            "Minimized",
            CAPTIONED | WS_MINIMIZEBOX,
            (480, 340, 120, 100),
        ),
        window(&maroon, "", BORDERED, (330, 120, 60, 60)),
    ];
    if !registered || made.contains(&0) {
        let _ = exe::stderr().print(format_args!("moveshow: the windows cannot be made\r\n"));
        return NO_WINDOW;
    }
    let [_, moved, sized, hidden, destroyed, minimized, above] = made;
    // 0: the windows painted; 1: they changed; 2: ready printed.
    let mut stage = 0;
    common::pump(|| match stage {
        0 => {
            stage = 1;
            ffi::MoveWindow(moved, 300, 200, 160, 120, 1);
            ffi::MoveWindow(sized, 440, 60, 120, 80, 1);
            ffi::ShowWindow(hidden, SW_HIDE);
            ffi::DestroyWindow(destroyed);
            ffi::ShowWindow(minimized, SW_MINIMIZE);
            ffi::SetForegroundWindow(above);
            true
        }
        1 => {
            stage = 2;
            let _ = exe::stdout().print(format_args!("{READY}\r\n"));
            false
        }
        _ => false,
    });
    0
}
