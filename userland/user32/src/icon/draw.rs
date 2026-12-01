//! DrawIconEx and DrawIcon: an icon's or cursor's image drawn into a DC as Windows 2000 draws one,
//! through gdi32: the mask ANDed onto the DC (SRCAND), then the color image (or a monochrome one's
//! XOR mask) XORed onto it (SRCINVERT), each a DIB of the image's bytes stretched to the size asked
//! (StretchDIBits, COLORONCOLOR: each pixel the one under its center), the DC's text black and its
//! background white meanwhile (a monochrome source's two colors).
//!
//! As the icons capture shows Windows 2000's:
//!
//! - DI_MASK alone copies the mask (SRCCOPY: white where transparent), DI_IMAGE alone the color
//!   image (black where transparent), DI_NORMAL (both) draws the icon; no DI_ flag draws nothing
//!   and answers TRUE;
//! - the size is `cx` by `cy`, 0 the image's own, or with DI_DEFAULTSIZE SM_CXICON by SM_CYICON;
//! - a flicker-free brush paints a bitmap of the size first, the icon drawn onto it, the whole
//!   copied into the DC (transparent pixels show the brush);
//! - no icon is FALSE with ERROR_INVALID_CURSOR_HANDLE, the DC untouched; no DC FALSE with
//!   ERROR_INVALID_HANDLE;
//! - DrawIcon is DrawIconEx with DI_NORMAL | DI_COMPAT | DI_DEFAULTSIZE: a 16 by 16 icon comes out
//!   32 by 32, a cursor at its place (not its hotspot's).
//!
//! DI_COMPAT (the system's default image of a cursor) and an animated cursor's step change nothing:
//! F2K has no animated cursors.

use rtl::dib::{COLORONCOLOR, SRCAND, SRCCOPY, SRCINVERT};
use rtl::display::{SM_CXICON, SM_CYICON};
use rtl::gdi::PATCOPY;
use rtl::icon::image::Image;
use rtl::winerror::ERROR_INVALID_HANDLE;

use super::image::{self, dib_info};
use crate::{failed, imports};

/// DrawIconEx's flags (winuser.h's DI_*).
pub const DI_MASK: u32 = 0x0001;
pub const DI_IMAGE: u32 = 0x0002;
pub const DI_NORMAL: u32 = 0x0003;
pub const DI_COMPAT: u32 = 0x0004;
pub const DI_DEFAULTSIZE: u32 = 0x0008;

/// DrawIconEx: `icon` drawn into `dc` at (`x`, `y`), `cx` by `cy`, as `flags` ask (see the module
/// notes); TRUE, or FALSE with the last error.
#[unsafe(export_name = "f2k_export_DrawIconEx")]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn draw_icon_ex(
    dc: usize,
    x: i32,
    y: i32,
    icon: usize,
    cx: i32,
    cy: i32,
    _step: u32,
    brush: usize,
    flags: u32,
) -> i32 {
    draw_icon_in(dc, (x, y), icon, (cx, cy), brush, flags) as i32
}

/// DrawIcon: `icon` drawn at (`x`, `y`) at the standard icon size (see the module notes).
#[unsafe(export_name = "f2k_export_DrawIcon")]
pub extern "system" fn draw_icon(dc: usize, x: i32, y: i32, icon: usize) -> i32 {
    let flags = DI_NORMAL | DI_COMPAT | DI_DEFAULTSIZE;
    draw_icon_in(dc, (x, y), icon, (0, 0), 0, flags) as i32
}

/// DrawIconEx's work, for user32's own drawing too (DrawState's DST_ICON, DrawCaption's DC_ICON).
pub fn draw_icon_in(
    dc: usize,
    (x, y): (i32, i32),
    icon: usize,
    (cx, cy): (i32, i32),
    brush: usize,
    flags: u32,
) -> bool {
    let Some((_, made)) = image::of_record(icon) else {
        return false;
    };
    if dc == 0 {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(false);
    }
    if flags & DI_NORMAL == 0 {
        return true;
    }
    let image = made.image();
    let side = |asked: i32, own: i32, metric: i32| match asked {
        0 if flags & DI_DEFAULTSIZE != 0 => crate::display::get_system_metrics(metric),
        0 => own,
        asked => asked,
    };
    let width = side(cx, image.width(), SM_CXICON);
    let height = side(cy, image.height(), SM_CYICON);
    if brush == 0 {
        return blit(dc, (x, y, width, height), &image, flags);
    }
    flicker_free(dc, (x, y, width, height), &image, brush, flags)
}

/// The image drawn onto a bitmap of the size painted with `brush` first, then copied into `dc`.
fn flicker_free(
    dc: usize,
    to: (i32, i32, i32, i32),
    image: &Image,
    brush: usize,
    flags: u32,
) -> bool {
    let (x, y, width, height) = to;
    let Some(memory) = imports::create_compatible_dc(dc) else {
        return false;
    };
    // A bitmap compatible with a DC holding a DIB section is one too, which leaves the last error
    // ERROR_NOT_ENOUGH_MEMORY (gdi32's); Windows 2000's DrawIconEx leaves it as it was.
    let error = imports::last_error();
    let bitmap = imports::create_compatible_bitmap(dc, width, height);
    imports::set_last_error(error);
    let Some(bitmap) = bitmap else {
        imports::delete_dc(memory);
        return false;
    };
    let old = imports::select_object(memory, bitmap);
    let old_brush = imports::select_object(memory, brush);
    imports::pat_blt(memory, 0, 0, width, height, PATCOPY);
    let drawn = blit(memory, (0, 0, width, height), image, flags)
        && imports::bit_blt(dc, (x, y), (width, height), memory, (0, 0), SRCCOPY);
    if let Some(old_brush) = old_brush {
        imports::select_object(memory, old_brush);
    }
    if let Some(old) = old {
        imports::select_object(memory, old);
    }
    imports::delete_object(bitmap);
    imports::delete_dc(memory);
    drawn
}

/// The image's mask and image stretched onto `dc`'s rectangle `to` as `flags` ask.
fn blit(dc: usize, to: (i32, i32, i32, i32), image: &Image, flags: u32) -> bool {
    let both = flags & DI_NORMAL == DI_NORMAL;
    let (w, h) = (image.width(), image.height());
    let stride = image.header.mask_stride() * h as usize;
    let text = imports::set_text_color(dc, 0x0000_0000);
    let background = imports::set_bk_color(dc, 0x00FF_FFFF);
    let mode = imports::set_stretch_blt_mode(dc, COLORONCOLOR);
    let mono = dib_info(w, h, 1);
    let mut drawn = true;
    if flags & DI_MASK != 0 {
        let rop = if both { SRCAND } else { SRCCOPY };
        let mask = &image.mask()[..stride];
        drawn &= imports::stretch_di_bits(dc, to, (w, h), mask, &mono, rop);
    }
    if flags & DI_IMAGE != 0 {
        let rop = if both { SRCINVERT } else { SRCCOPY };
        drawn &= match image.color() {
            Some(pixels) => {
                let info = dib_info(w, h, 32);
                imports::stretch_di_bits(dc, to, (w, h), pixels, &info[..40], rop)
            }
            None => imports::stretch_di_bits(dc, to, (w, h), &image.mask()[stride..], &mono, rop),
        };
    }
    imports::set_stretch_blt_mode(dc, mode);
    imports::set_bk_color(dc, background);
    imports::set_text_color(dc, text);
    drawn
}
