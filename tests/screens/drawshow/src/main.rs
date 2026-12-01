//! drawshow.exe: a top-level window whose client area shows user32's drawing helpers, for
//! test_drawshow.py to look at. Its WM_PAINT draws, through BeginPaint's DC in the stock System
//! font, black text on the white client area:
//!
//! - row 1 (y 8): DrawStateW's DST_TEXT "Normal" at x 8, DSS_DISABLED "Disabled" at 80, DSS_UNION
//!   "Union" at 170, DSS_MONO "Mono" in a red brush at 230;
//! - row 2 (y 32): a 16x16 monochrome X drawn by DrawStateW's DST_BITMAP at x 8, DSS_DISABLED at
//!   32, DSS_UNION at 56; DST_PREFIXTEXT "&Prefixed" at 90, DSS_DISABLED "D&isabled" at 180;
//! - row 3 (y 60): GrayStringW "Grayed string" at x 8, and in a red brush at 150;
//! - rows 4 to 6: DrawCaption into (8, 88)-(292, 106) with DC_ACTIVE | DC_TEXT | DC_GRADIENT, into
//!   (8, 110)-(292, 128) with DC_TEXT (inactive, solid), into (8, 132)-(292, 150) with DC_INBUTTON
//!   | DC_TEXT: the window's title, "Drawing Helpers";
//! - row 7 (y 160): TabbedTextOutW "Name<tab>Size<tab>Date" with stops at 80 and 160; row 8 (y
//!   180): "a<tab>b<tab>c" with no stops (one every 8 average widths);
//! - row 9 (y 204): DrawFrameControl's checked check box (8, 204)-(21, 217), checked radio button
//!   (28, 204)-(40, 216), scroll arrow up (48, 204)-(64, 220), push button (70, 204)-(110, 222),
//!   menu check mark (116, 204)-(132, 220); DrawEdge's EDGE_RAISED BF_DIAGONAL_ENDBOTTOMRIGHT in
//!   (140, 204)-(160, 224); DrawTextW's "A long line cut short by an ellipsis" with DT_END_ELLIPSIS
//!   in (170, 204)-(292, 222).
//!
//! `drawshow icons` shows the icons' sheet instead ([`icons`]), in a window titled "Icons".
//!
//! It prints `drawshow: ready` once the window shows and its queue is idle; Alt+F4 closes the
//! window (the default procedure's SC_CLOSE), which ends it with 0.

#![no_std]
#![no_main]

use common::{TopLevel, Wide};
use exe::winuser::{COLOR_WINDOW, WM_PAINT, WS_CAPTION, WS_SYSMENU, WS_VISIBLE};

exe::entry!(main);

mod icons;

/// The calls drawshow makes, as user32 and gdi32 export them: the shared ones, and its own.
mod ffi {
    pub use common::ffi::*;

    // Handles and numbers only (see common::ffi), but for the strings, rectangles and stops.
    #[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        pub fn DrawStateW(
            dc: usize,
            brush: usize,
            proc: usize,
            l_data: usize,
            w_data: usize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
        pub fn GrayStringW(
            dc: usize,
            brush: usize,
            proc: usize,
            data: usize,
            count: i32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
        ) -> i32;
        pub safe fn DrawCaption(window: usize, dc: usize, rect: &Rect, flags: u32) -> i32;
        pub fn TabbedTextOutW(
            dc: usize,
            x: i32,
            y: i32,
            text: *const u16,
            count: i32,
            stop_count: i32,
            stops: *const i32,
            origin: i32,
        ) -> i32;
        pub safe fn DrawFrameControl(dc: usize, rect: &mut Rect, kind: u32, state: u32) -> i32;
        pub safe fn DrawEdge(dc: usize, rect: &mut Rect, edge: u32, flags: u32) -> i32;
        pub fn DrawTextW(
            dc: usize,
            text: *const u16,
            count: i32,
            rect: &mut Rect,
            format: u32,
        ) -> i32;
        pub fn CreateIcon(
            instance: usize,
            width: i32,
            height: i32,
            planes: u32,
            bits_per_pixel: u32,
            and: *const u8,
            xor: *const u8,
        ) -> usize;
        pub safe fn DrawIconEx(
            dc: usize,
            x: i32,
            y: i32,
            icon: usize,
            cx: i32,
            cy: i32,
            step: u32,
            brush: usize,
            flags: u32,
        ) -> i32;
        pub safe fn DrawIcon(dc: usize, x: i32, y: i32, icon: usize) -> i32;
        /// LoadIconW with no module: `name` is an IDI_ id, never read as memory.
        pub safe fn LoadIconW(instance: usize, name: usize) -> usize;
    }

    #[link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        pub fn CreateBitmap(
            width: i32,
            height: i32,
            planes: u32,
            bits_per_pixel: u32,
            bits: *const u8,
        ) -> usize;
    }
}

/// The window's styles: a caption with its system menu, a fixed frame.
const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_VISIBLE;

/// The line printed once the window shows and the queue is idle.
const READY: &str = "drawshow: ready";
/// The exit code when the window cannot be made.
const NO_WINDOW: u32 = 1;

/// winuser.h's values drawshow uses.
const DST_TEXT: u32 = 0x0001;
const DST_PREFIXTEXT: u32 = 0x0002;
const DST_BITMAP: u32 = 0x0004;
const DSS_UNION: u32 = 0x0010;
const DSS_DISABLED: u32 = 0x0020;
const DSS_MONO: u32 = 0x0080;
const DC_ACTIVE: u32 = 0x0001;
const DC_TEXT: u32 = 0x0008;
const DC_INBUTTON: u32 = 0x0010;
const DC_GRADIENT: u32 = 0x0020;
const DFC_MENU: u32 = 2;
const DFC_SCROLL: u32 = 3;
const DFC_BUTTON: u32 = 4;
const DFCS_BUTTONCHECK: u32 = 0x0000;
const DFCS_BUTTONRADIO: u32 = 0x0004;
const DFCS_BUTTONPUSH: u32 = 0x0010;
const DFCS_SCROLLUP: u32 = 0x0000;
const DFCS_MENUCHECK: u32 = 0x0001;
const DFCS_CHECKED: u32 = 0x0400;
const EDGE_RAISED: u32 = 0x0005;
const BF_DIAGONAL_ENDBOTTOMRIGHT: u32 = 0x001C;
const DT_SINGLELINE: u32 = 0x0020;
const DT_END_ELLIPSIS: u32 = 0x8000;
const TRANSPARENT: i32 = 1;

const RED: u32 = 0x0000_00FF;

/// The 16x16 monochrome X: two diagonals two pixels wide, black (0 bits) on white, its rows two
/// bytes each.
fn cross() -> [u8; 32] {
    let mut bits = [0xFFu8; 32];
    for y in 0..16usize {
        for x in [y, y + 1, 15 - y, 16 - y] {
            if x < 16 {
                bits[2 * y + x / 8] &= !(0x80 >> (x % 8));
            }
        }
    }
    bits
}

/// `text` drawn by DrawStateW in `flags` at (`x`, `y`), its own size, with `brush`.
fn state_text(dc: usize, text: &str, (x, y): (i32, i32), flags: u32, brush: usize) {
    let wide = Wide::of(text);
    // SAFETY: the string lives for the call; no DrawStateProc.
    unsafe { ffi::DrawStateW(dc, brush, 0, wide.as_ptr() as usize, 0, x, y, 0, 0, flags) };
}

/// The sheet (see the module notes), drawn into `dc` of `window`.
fn draw(window: usize, dc: usize) {
    ffi::SaveDC(dc);
    ffi::SetBkMode(dc, TRANSPARENT);
    let red = ffi::CreateSolidBrush(RED);
    state_text(dc, "Normal", (8, 8), DST_TEXT, 0);
    state_text(dc, "Disabled", (80, 8), DST_TEXT | DSS_DISABLED, 0);
    state_text(dc, "Union", (170, 8), DST_TEXT | DSS_UNION, 0);
    state_text(dc, "Mono", (230, 8), DST_TEXT | DSS_MONO, red);

    let bits = cross();
    // SAFETY: the rows, two bytes each for 16 rows, live for the call.
    let x = unsafe { ffi::CreateBitmap(16, 16, 1, 1, bits.as_ptr()) };
    for (left, flags) in [(8, 0), (32, DSS_DISABLED), (56, DSS_UNION)] {
        // SAFETY: a bitmap handle; no DrawStateProc.
        unsafe { ffi::DrawStateW(dc, 0, 0, x, 0, left, 32, 0, 0, DST_BITMAP | flags) };
    }
    ffi::DeleteObject(x);
    state_text(dc, "&Prefixed", (90, 32), DST_PREFIXTEXT, 0);
    state_text(dc, "D&isabled", (180, 32), DST_PREFIXTEXT | DSS_DISABLED, 0);

    let gray = Wide::of("Grayed string");
    for (brush, left) in [(0, 8), (red, 150)] {
        // SAFETY: the string lives for the call; no OutputProc.
        unsafe { ffi::GrayStringW(dc, brush, 0, gray.as_ptr() as usize, 0, left, 60, 0, 0) };
    }
    ffi::DeleteObject(red);

    for (top, flags) in [
        (88, DC_ACTIVE | DC_TEXT | DC_GRADIENT),
        (110, DC_TEXT),
        (132, DC_INBUTTON | DC_TEXT),
    ] {
        let bar = ffi::Rect {
            left: 8,
            top,
            right: 292,
            bottom: top + 18,
        };
        ffi::DrawCaption(window, dc, &bar, flags);
    }
    ffi::SetBkMode(dc, TRANSPARENT);

    let stops = [80, 160];
    let columns = Wide::of("Name\tSize\tDate");
    let plain = Wide::of("a\tb\tc");
    // SAFETY: the string and the stops live for the call.
    unsafe { ffi::TabbedTextOutW(dc, 8, 160, columns.as_ptr(), 14, 2, stops.as_ptr(), 8) };
    // SAFETY: the string lives for the call; no stops.
    unsafe { ffi::TabbedTextOutW(dc, 8, 180, plain.as_ptr(), 5, 0, core::ptr::null(), 8) };

    let controls = [
        (8, 21, 217, DFC_BUTTON, DFCS_BUTTONCHECK | DFCS_CHECKED),
        (28, 40, 216, DFC_BUTTON, DFCS_BUTTONRADIO | DFCS_CHECKED),
        (48, 64, 220, DFC_SCROLL, DFCS_SCROLLUP),
        (70, 110, 222, DFC_BUTTON, DFCS_BUTTONPUSH),
        (116, 132, 220, DFC_MENU, DFCS_MENUCHECK),
    ];
    for (left, right, bottom, kind, state) in controls {
        let mut rect = ffi::Rect {
            left,
            top: 204,
            right,
            bottom,
        };
        ffi::DrawFrameControl(dc, &mut rect, kind, state);
    }
    let mut corner = ffi::Rect {
        left: 140,
        top: 204,
        right: 160,
        bottom: 224,
    };
    ffi::DrawEdge(dc, &mut corner, EDGE_RAISED, BF_DIAGONAL_ENDBOTTOMRIGHT);
    let long = Wide::of("A long line cut short by an ellipsis");
    let mut cut = ffi::Rect {
        left: 170,
        top: 204,
        right: 292,
        bottom: 222,
    };
    let format = DT_SINGLELINE | DT_END_ELLIPSIS;
    // SAFETY: the string lives for the call.
    unsafe { ffi::DrawTextW(dc, long.as_ptr(), long.len(), &mut cut, format) };
    ffi::RestoreDC(dc, -1);
}

/// The program's own icon, for the icons' sheet (0: the helpers' sheet shows).
static OWN_ICON: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// The window's procedure: WM_PAINT draws the sheet; the rest is the shared one's.
extern "system" fn procedure(window: usize, message: u32, wparam: usize, lparam: isize) -> isize {
    if message != WM_PAINT {
        return common::procedure(window, message, wparam, lparam);
    }
    let own = OWN_ICON.load(core::sync::atomic::Ordering::Relaxed);
    match own {
        0 => common::paint(window, |dc| draw(window, dc)),
        own => common::paint(window, |dc| icons::draw(window, dc, own)),
    }
    0
}

/// Whether the command line asks for the icons' sheet: its last word is `icons`.
fn icons_asked() -> bool {
    let line = exe::command_line();
    let word: [u16; 5] = [105, 99, 111, 110, 115];
    let trimmed = line
        .iter()
        .rposition(|&unit| unit != u16::from(b' '))
        .map_or(&line[..0], |end| &line[..=end]);
    trimmed.ends_with(&word)
}

fn main() -> u32 {
    let sheet = icons_asked();
    if sheet {
        OWN_ICON.store(icons::own_icon(), core::sync::atomic::Ordering::Relaxed);
    }
    let made = TopLevel {
        class: "DrawShow",
        title: if sheet { "Icons" } else { "Drawing Helpers" },
        procedure,
        background: COLOR_WINDOW + 1,
        style: STYLE,
        client: (300, 232),
        menu: 0,
    }
    .create();
    let Some(window) = made else {
        let _ = exe::stderr().print(format_args!("drawshow: the window cannot be made\r\n"));
        return NO_WINDOW;
    };
    if sheet {
        icons::set_small_icon(window.handle);
        icons::add_statics(&window);
    }
    window.to_foreground();
    common::pump_ready(READY);
    0
}
