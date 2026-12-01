//! DrawStateW and DrawStateA: an image (a text, a prefixed text, a bitmap, an icon, or what the
//! caller's DrawStateProc draws) drawn at (x, y) in a state: normal, disabled, dithered or in one
//! brush's color.
//!
//! As Windows 2000's (the drawhelp capture's state block):
//!
//! - The size is cx by cy, or with either 0 the image's own: a text's extent in the DC's font and
//!   the font's height (a prefixed text's without its `&`s), a bitmap's size, SM_CXICON by
//!   SM_CYICON for an icon. A text's wData is its length, 0 (or less) for the whole NUL-terminated
//!   string.
//! - DSS_NORMAL draws the image straight into the DC: a text in the DC's font and colors (DST_TEXT
//!   with no prefix, DST_PREFIXTEXT underlining as DrawText does, DSS_HIDEPREFIX and DSS_PREFIXONLY
//!   as DT_HIDEPREFIX and DT_PREFIXONLY), a bitmap copied (SRCCOPY: a monochrome one in the DC's
//!   text and background colors), the DrawStateProc called with the caller's DC, its answer
//!   DrawState's.
//! - DSS_UNION, DSS_DISABLED and DSS_MONO draw the image black on white into a monochrome mask
//!   ([`super::mask`]), the DrawStateProc called with the mask's DC; DSS_UNION dithers it. The mask
//!   is then painted: DSS_DISABLED embossed, in COLOR_3DHILIGHT a pixel down and to the right and
//!   in COLOR_3DSHADOW over it; otherwise in the caller's brush, or COLOR_WINDOWFRAME's for none.
//! - DSS_RIGHT changes nothing (the capture's "ab" in a box 100 wide stays on the left).
//! - An icon draws nothing yet: icons hold no image until U11's DrawIconEx (logged); DrawState
//!   still answers TRUE, as for a drawn one.
//! - A type that is none (the capture's 7) is FALSE, the last error untouched.

use rtl::dib::SRCCOPY;
use rtl::display::{COLOR_3DHILIGHT, COLOR_3DSHADOW, COLOR_WINDOWFRAME, SM_CXICON, SM_CYICON};
use rtl::edge::{InBuf, InStr, InWStr};
use rtl::gdi::{sys_color_brush, Rect};

use super::mask::Mask;
use super::text::{lay_out, Params};
use super::{DT_CALCRECT, DT_HIDEPREFIX, DT_NOCLIP, DT_NOPREFIX, DT_PREFIXONLY, DT_SINGLELINE};
use crate::imports;

/// DrawState's image types (winuser.h's DST_*).
pub const DST_COMPLEX: u32 = 0x0000;
pub const DST_TEXT: u32 = 0x0001;
pub const DST_PREFIXTEXT: u32 = 0x0002;
pub const DST_ICON: u32 = 0x0003;
pub const DST_BITMAP: u32 = 0x0004;

/// DrawState's states (winuser.h's DSS_*).
pub const DSS_NORMAL: u32 = 0x0000;
pub const DSS_UNION: u32 = 0x0010;
pub const DSS_DISABLED: u32 = 0x0020;
pub const DSS_MONO: u32 = 0x0080;
pub const DSS_HIDEPREFIX: u32 = 0x0200;
pub const DSS_PREFIXONLY: u32 = 0x0400;
pub const DSS_RIGHT: u32 = 0x8000;

/// The image DrawState draws.
#[derive(Clone, Copy, Debug)]
pub enum Image<'a> {
    /// The DrawStateProc at `proc`, with the caller's data.
    Complex {
        proc: u32,
        data: (usize, usize),
    },
    /// A text, its `&`s prefixes or not.
    Text {
        units: &'a [u16],
        prefix: bool,
    },
    Icon(usize),
    Bitmap(usize),
}

/// The icons logged once a process.
static ICON_LOGGED: rtl::stub::Logged<1> = rtl::stub::Logged::new();

impl Image<'_> {
    /// DrawText's format for a text image in `flags`' state.
    fn format(prefix: bool, flags: u32) -> u32 {
        let mut format = DT_SINGLELINE | DT_NOCLIP;
        if !prefix {
            format |= DT_NOPREFIX;
        }
        if flags & DSS_HIDEPREFIX != 0 {
            format |= DT_HIDEPREFIX;
        }
        if flags & DSS_PREFIXONLY != 0 {
            format |= DT_PREFIXONLY;
        }
        format
    }

    /// The image's own size in `dc`; none when it has none.
    fn size(&self, dc: usize) -> Option<(i32, i32)> {
        match *self {
            Image::Complex { .. } => None,
            Image::Text { units, prefix } => {
                let format = Image::format(prefix, 0) | DT_CALCRECT;
                let laid = lay_out(dc, units, Rect::default(), format, &Params::default());
                Some((laid.rect.right - laid.rect.left, laid.answer))
            }
            Image::Icon(_) => Some((
                crate::display::get_system_metrics(SM_CXICON),
                crate::display::get_system_metrics(SM_CYICON),
            )),
            Image::Bitmap(bitmap) => imports::bitmap_size(bitmap),
        }
    }

    /// The image drawn into `dc` at (`x`, `y`), `size` large, in `flags`' state (its prefixes);
    /// whether it was (a DrawStateProc's answer).
    fn draw(&self, dc: usize, (x, y): (i32, i32), size: (i32, i32), flags: u32) -> bool {
        match *self {
            Image::Complex { proc, data } => {
                // The DrawStateProc draws from its DC's origin: (x, y) for the call.
                let origin = imports::viewport_origin(dc).unwrap_or((0, 0));
                let moved = (origin.0 + x, origin.1 + y);
                let placed = (x, y) != (0, 0) && imports::set_viewport_origin(dc, moved);
                let answer = imports::call_draw_state_procedure(proc, dc, data, size);
                if placed {
                    imports::set_viewport_origin(dc, origin);
                }
                answer != 0
            }
            Image::Text { units, prefix } => {
                let rect = Rect::new(x, y, x + size.0, y + size.1);
                let format = Image::format(prefix, flags);
                lay_out(dc, units, rect, format, &Params::default());
                true
            }
            Image::Icon(icon) => {
                let args = [dc as u64, 0, 0, icon as u64];
                // SAFETY: DrawState's first arguments, as numbers: nothing the log reads.
                unsafe {
                    crate::stub::unhandled_once(
                        &ICON_LOGGED,
                        0,
                        &crate::spec::DrawStateW,
                        "DST_ICON draws nothing yet: icons hold no image (U11's DrawIconEx)",
                        &args,
                    )
                };
                true
            }
            Image::Bitmap(bitmap) => {
                let Some(source) = imports::create_compatible_dc(dc) else {
                    return false;
                };
                let old = imports::select_object(source, bitmap);
                let done = imports::bit_blt(dc, (x, y), size, source, (0, 0), SRCCOPY);
                if let Some(old) = old {
                    imports::select_object(source, old);
                }
                imports::delete_dc(source);
                done
            }
        }
    }
}

/// A system color's brush, as a handle.
fn color_brush(index: u32) -> usize {
    sys_color_brush(index).map_or(0, |brush| brush as usize)
}

/// DrawState's work: `image` drawn into `dc` at (`x`, `y`), `cx` by `cy` (0: its own size), in
/// `flags`' state with `brush` (see the module notes); whether it was.
pub fn draw_state_in(
    dc: usize,
    brush: usize,
    image: Image,
    (x, y): (i32, i32),
    (cx, cy): (i32, i32),
    flags: u32,
) -> bool {
    let size = if cx == 0 || cy == 0 {
        image.size(dc).unwrap_or((cx, cy))
    } else {
        (cx, cy)
    };
    if flags & (DSS_UNION | DSS_DISABLED | DSS_MONO) == 0 {
        return image.draw(dc, (x, y), size, flags);
    }
    let Some(mask) = Mask::new(dc, size.0, size.1) else {
        return false;
    };
    if !image.draw(mask.dc, (0, 0), size, flags) {
        return false;
    }
    if flags & DSS_UNION != 0 {
        mask.dither();
    }
    if flags & DSS_DISABLED != 0 {
        let lit = mask.paint(dc, (x + 1, y + 1), color_brush(COLOR_3DHILIGHT));
        return mask.paint(dc, (x, y), color_brush(COLOR_3DSHADOW)) && lit;
    }
    let brush = if brush == 0 {
        color_brush(COLOR_WINDOWFRAME)
    } else {
        brush
    };
    mask.paint(dc, (x, y), brush)
}

/// DrawStateW: the image `kind` (fuFlags' low bits) names drawn in the state its other bits name
/// (see the module notes); TRUE, or FALSE for a type that is none, a DrawStateProc answering
/// FALSE, or a DC gdi32 refuses.
///
/// # Safety
///
/// lData and wData as `fuFlags`' type reads them: for a text, the caller's string (`w_data` units,
/// or NUL-terminated); a DrawStateProc's address, as for the platform's.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_DrawStateW")]
pub unsafe extern "system" fn draw_state_w(
    dc: usize,
    brush: usize,
    proc: u32,
    l_data: usize,
    w_data: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> u32 {
    let at = (x, y);
    let size = (cx, cy);
    let done = match flags & 0xF {
        DST_TEXT | DST_PREFIXTEXT => {
            let prefix = flags & 0xF == DST_PREFIXTEXT;
            let string = l_data as *const u16;
            let units = if (w_data as isize) > 0 {
                // SAFETY: the caller's string, `w_data` units long.
                unsafe { InBuf::new(string, w_data) }
            } else {
                // SAFETY: the caller's string, NUL-terminated.
                unsafe { InWStr::new(string) }.units()
            };
            super::calls::with_units(units, |units| {
                let image = Image::Text { units, prefix };
                draw_state_in(dc, brush, image, at, size, flags)
            })
            .unwrap_or(false)
        }
        kind => match other_image(kind, proc, l_data, w_data) {
            Some(image) => draw_state_in(dc, brush, image, at, size, flags),
            None => false,
        },
    };
    done as u32
}

/// The image of a type other than the texts; none for a type that is none.
fn other_image<'a>(kind: u32, proc: u32, l_data: usize, w_data: usize) -> Option<Image<'a>> {
    match kind {
        DST_COMPLEX => Some(Image::Complex {
            proc,
            data: (l_data, w_data),
        }),
        DST_ICON => Some(Image::Icon(l_data)),
        DST_BITMAP => Some(Image::Bitmap(l_data)),
        _ => None,
    }
}

/// DrawStateA: DrawStateW's, a text ANSI (converted to its wide form).
///
/// # Safety
///
/// As DrawStateW's, a text's string ANSI (`w_data` bytes, or NUL-terminated).
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_DrawStateA")]
pub unsafe extern "system" fn draw_state_a(
    dc: usize,
    brush: usize,
    proc: u32,
    l_data: usize,
    w_data: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> u32 {
    let kind = flags & 0xF;
    if kind != DST_TEXT && kind != DST_PREFIXTEXT {
        // SAFETY: the caller's arguments, which hold no string.
        return unsafe { draw_state_w(dc, brush, proc, l_data, w_data, x, y, cx, cy, flags) };
    }
    let string = l_data as *const u8;
    let bytes = if (w_data as isize) > 0 {
        // SAFETY: the caller's string, `w_data` bytes long.
        unsafe { InBuf::new(string, w_data) }.bytes()
    } else {
        // SAFETY: the caller's string, NUL-terminated.
        unsafe { InStr::new(string) }.bytes()
    };
    let done = crate::with_wide(bytes, |units| {
        let image = Image::Text {
            units,
            prefix: kind == DST_PREFIXTEXT,
        };
        draw_state_in(dc, brush, image, (x, y), (cx, cy), flags)
    });
    done.unwrap_or(false) as u32
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::imports::host::canvas::*;

    // The calls a DrawStateProc saw.
    std::thread_local! {
        static SEEN: core::cell::RefCell<Vec<(usize, usize, usize, i32, i32)>> =
            const { core::cell::RefCell::new(Vec::new()) };
    }

    fn complex(dc: usize, l: usize, w: usize, cx: i32, cy: i32) -> u32 {
        SEEN.with(|seen| seen.borrow_mut().push((dc, l, w, cx, cy)));
        (l != 0) as u32
    }

    /// DSS_NORMAL's DST_COMPLEX calls the DrawStateProc once with the caller's DC, data and size,
    /// its answer DrawState's; a type that is none is FALSE.
    ///
    /// Pins: user32.DrawStateW
    #[test]
    fn the_complex_image_and_a_type_that_is_none() {
        reset_canvas();
        let proc = draw_state_procedure(complex);
        // SAFETY: a DrawStateProc of the test's own; no string.
        let (yes, no, none) = unsafe {
            (
                draw_state_w(CANVAS_DC, 0, proc, 0x1234, 0x5678, 2, 3, 10, 6, DST_COMPLEX),
                draw_state_w(CANVAS_DC, 0, proc, 0, 0, 2, 3, 10, 6, DST_COMPLEX),
                draw_state_w(CANVAS_DC, 0, 0, 0, 0, 2, 2, 10, 10, 7),
            )
        };
        assert_eq!((yes, no, none), (1, 0, 0));
        let seen = SEEN.with(|seen| seen.borrow().clone());
        assert_eq!(
            seen,
            [(CANVAS_DC, 0x1234, 0x5678, 10, 6), (CANVAS_DC, 0, 0, 10, 6)]
        );
    }

    /// DST_TEXT draws its wData units (the whole string for 0) at (x, y), no prefix; DSS_RIGHT
    /// changes nothing; DST_PREFIXTEXT's `&` underlines.
    ///
    /// Pins: user32.DrawStateW, user32.DrawStateA
    #[test]
    fn the_texts() {
        reset_canvas();
        let wide: Vec<u16> = "&Ab cd\0".encode_utf16().collect();
        let text = wide.as_ptr() as usize;
        // SAFETY: the test's own string.
        unsafe {
            draw_state_w(CANVAS_DC, 0, 0, text, 3, 2, 4, 0, 0, DST_TEXT);
            draw_state_w(
                CANVAS_DC,
                0,
                0,
                text,
                0,
                0,
                0,
                100,
                20,
                DST_TEXT | DSS_RIGHT,
            );
            draw_state_w(CANVAS_DC, 0, 0, text, 3, 0, 0, 0, 0, DST_PREFIXTEXT);
            draw_state_a(
                CANVAS_DC,
                0,
                0,
                c"Draw".as_ptr() as usize,
                2,
                1,
                1,
                0,
                0,
                DST_TEXT,
            );
        }
        let drawn: Vec<(i32, i32, std::string::String)> = canvas(|canvas| {
            canvas
                .text
                .iter()
                .map(|t| (t.x, t.y, t.text.clone()))
                .collect()
        });
        assert_eq!(
            drawn,
            [
                (2, 4, "&Ab".into()),
                (0, 0, "&Ab cd".into()),
                (0, 0, "Ab".into()),
                (1, 1, "Dr".into()),
            ]
        );
    }
}
