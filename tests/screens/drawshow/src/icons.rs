//! `drawshow icons`: a second sheet, of icons drawn by user32 (DrawIconEx, DrawIcon, DrawCaption's
//! DC_ICON, DrawState's DST_ICON), on the white client area:
//!
//! - row 1 (y 8): the program's own 16x16 icon (CreateIcon, 32 bits: diagonal bands of the VGA's
//!   colors, its top left corner transparent, where x + y < 4) by DrawIconEx with DI_NORMAL at x 8,
//!   DI_MASK at 32, DI_IMAGE at 56, DI_NORMAL stretched to 32x32 at 80, and DI_NORMAL over a yellow
//!   flicker-free brush at 120;
//! - row 2 (y 48): DrawIcon of the stock icons IDI_APPLICATION, IDI_HAND, IDI_QUESTION,
//!   IDI_EXCLAMATION, IDI_ASTERISK and IDI_WINLOGO, 32x32 each, at x 8, 48, 88, 128, 168, 208;
//! - rows 3 and 4: DrawCaption into (8, 92)-(292, 110) with DC_ACTIVE | DC_ICON | DC_TEXT |
//!   DC_GRADIENT, and into (8, 114)-(292, 132) with DC_ICON | DC_TEXT: the window's small icon
//!   (WM_SETICON's IDI_APPLICATION, drawn 16x16) and its title, "Icons";
//! - row 5 (y 140): DrawStateW's DST_ICON of IDI_APPLICATION at x 8, DSS_DISABLED at 48; then two
//!   SS_ICON statics (children, on COLOR_3DFACE): IDI_HAND by STM_SETICON at x 96 (sized to the
//!   icon, 32x32), and IDI_QUESTION by STM_SETIMAGE (IMAGE_ICON) in a 48x48 SS_CENTERIMAGE one at x
//!   140, the icon centred in it.
//!
//! The window's own caption shows its small icon too (WM_SETICON's IDI_APPLICATION).

use crate::ffi;

/// winuser.h's values the sheet uses.
const DI_MASK: u32 = 0x0001;
const DI_IMAGE: u32 = 0x0002;
const DI_NORMAL: u32 = 0x0003;
const DC_ACTIVE: u32 = 0x0001;
const DC_ICON: u32 = 0x0004;
const DC_TEXT: u32 = 0x0008;
const DC_GRADIENT: u32 = 0x0020;
const DST_ICON: u32 = 0x0003;
const DSS_DISABLED: u32 = 0x0020;
const WM_SETICON: u32 = 0x0080;
const ICON_SMALL: usize = 0;
const IDI_APPLICATION: usize = 32512;
const IDI_HAND: usize = 32513;
const IDI_QUESTION: usize = 32514;
const SS_ICON: u32 = 0x0003;
const SS_CENTERIMAGE: u32 = 0x0200;
const STM_SETICON: u32 = 0x0170;
const STM_SETIMAGE: u32 = 0x0172;
const IMAGE_ICON: usize = 1;

/// The VGA's 16 colors as 0x00RRGGBB.
const VGA: [u32; 16] = [
    0x000000, 0x800000, 0x008000, 0x808000, 0x000080, 0x800080, 0x008080, 0xC0C0C0, 0x808080,
    0xFF0000, 0x00FF00, 0xFFFF00, 0x0000FF, 0xFF00FF, 0x00FFFF, 0xFFFFFF,
];

/// The program's icon: CreateIcon of its AND plane (rows of two bytes) and its 32-bit XOR plane.
pub fn own_icon() -> usize {
    let mut and = [0u8; 32];
    let mut xor = [0u32; 256];
    for y in 0..16usize {
        for x in 0..16usize {
            if x + y < 4 {
                and[2 * y + x / 8] |= 0x80 >> (x % 8);
            } else {
                xor[16 * y + x] = VGA[(x / 2 + y / 2) % 15 + 1];
            }
        }
    }
    // SAFETY: the planes, 16 rows each, live for the call.
    unsafe {
        ffi::CreateIcon(
            common::module(),
            16,
            16,
            1,
            32,
            and.as_ptr(),
            xor.as_ptr().cast(),
        )
    }
}

/// The window's small icon set to the stock application icon (WM_SETICON).
pub fn set_small_icon(window: usize) {
    let icon = ffi::LoadIconW(0, IDI_APPLICATION);
    // SAFETY: a handle in lParam, nothing read as memory.
    unsafe { ffi::SendMessageW(window, WM_SETICON, ICON_SMALL, icon as isize) };
}

/// The sheet's two SS_ICON statics, children of `window` (see the module notes).
pub fn add_statics(window: &common::Window) {
    let hand = window.child("Static", 0, SS_ICON, "", (96, 140, 0, 0), 1);
    let hand_icon = ffi::LoadIconW(0, IDI_HAND);
    // SAFETY: a handle in wParam, nothing read as memory.
    unsafe { ffi::SendMessageW(hand, STM_SETICON, hand_icon, 0) };
    let style = SS_ICON | SS_CENTERIMAGE;
    let question = window.child("Static", 0, style, "", (140, 140, 48, 48), 2);
    let question_icon = ffi::LoadIconW(0, IDI_QUESTION);
    // SAFETY: a handle in lParam, nothing read as memory.
    unsafe { ffi::SendMessageW(question, STM_SETIMAGE, IMAGE_ICON, question_icon as isize) };
}

/// The sheet (see the module notes), drawn into `dc` of `window`; `own` the program's icon.
pub fn draw(window: usize, dc: usize, own: usize) {
    for (left, flags) in [(8, DI_NORMAL), (32, DI_MASK), (56, DI_IMAGE)] {
        ffi::DrawIconEx(dc, left, 8, own, 0, 0, 0, 0, flags);
    }
    ffi::DrawIconEx(dc, 80, 8, own, 32, 32, 0, 0, DI_NORMAL);
    let yellow = ffi::CreateSolidBrush(0x0000_FFFF);
    ffi::DrawIconEx(dc, 120, 8, own, 0, 0, 0, yellow, DI_NORMAL);
    ffi::DeleteObject(yellow);

    for (index, id) in (32512..=32517usize).enumerate() {
        let icon = ffi::LoadIconW(0, id);
        ffi::DrawIcon(dc, 8 + 40 * index as i32, 48, icon);
    }

    for (top, flags) in [
        (92, DC_ACTIVE | DC_ICON | DC_TEXT | DC_GRADIENT),
        (114, DC_ICON | DC_TEXT),
    ] {
        let bar = ffi::Rect {
            left: 8,
            top,
            right: 292,
            bottom: top + 18,
        };
        ffi::DrawCaption(window, dc, &bar, flags);
    }

    let application = ffi::LoadIconW(0, IDI_APPLICATION);
    for (left, flags) in [(8, 0), (48, DSS_DISABLED)] {
        // SAFETY: an icon handle; no DrawStateProc.
        unsafe { ffi::DrawStateW(dc, 0, 0, application, 0, left, 140, 0, 0, DST_ICON | flags) };
    }
}
