//! gdi32's imports: brushes, DCs, text, fonts and bitmaps.

use rtl::gdi::Rect;

use super::raw;

/// CreateSolidBrush: a brush of `color`; none when gdi32 could make none.
pub fn create_solid_brush(color: u32) -> Option<usize> {
    // SAFETY: no pointers.
    let brush = unsafe { raw::CreateSolidBrush(color) };
    (brush != 0).then_some(brush)
}

/// DeleteObject: `object` deleted.
pub fn delete_object(object: usize) {
    // SAFETY: no pointers.
    unsafe { raw::DeleteObject(object) };
}

/// SelectObject: `object` selected into `dc`, the object it replaces answered; none when gdi32
/// refused it.
pub fn select_object(dc: usize, object: usize) -> Option<usize> {
    // SAFETY: no pointers.
    let previous = unsafe { raw::SelectObject(dc, object) };
    (previous != 0).then_some(previous)
}

/// PatBlt: the rectangle at (`x`, `y`), `width` by `height`, of `dc` painted with its brush by
/// `rop`; whether it was.
pub fn pat_blt(dc: usize, x: i32, y: i32, width: i32, height: i32, rop: u32) -> bool {
    // SAFETY: no pointers.
    unsafe { raw::PatBlt(dc, x, y, width, height, rop) != 0 }
}

/// GetTextColor: `dc`'s text color.
pub fn text_color(dc: usize) -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::GetTextColor(dc) }
}

/// SetTextColor: `dc`'s text color set, the previous one answered.
pub fn set_text_color(dc: usize, color: u32) -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::SetTextColor(dc, color) }
}

/// SetBkColor: `dc`'s background color set, the previous one answered.
pub fn set_bk_color(dc: usize, color: u32) -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::SetBkColor(dc, color) }
}

/// ExtTextOutW: `units` drawn into `dc` at (`x`, `y`) with ExtTextOut's `options` and rectangle;
/// whether they were.
pub fn ext_text_out(
    dc: usize,
    x: i32,
    y: i32,
    options: u32,
    rect: Option<&Rect>,
    units: &[u16],
) -> bool {
    let rect = rect.map_or(core::ptr::null(), core::ptr::from_ref);
    // SAFETY: gdi32 reads the rectangle and the units, which live for the call; no advances.
    unsafe {
        raw::ExtTextOutW(
            dc,
            x,
            y,
            options,
            rect,
            units.as_ptr(),
            units.len() as u32,
            core::ptr::null(),
        ) != 0
    }
}

/// GetTextExtentPointW: the width of `units` in `dc`'s font; none when gdi32 could not say.
pub fn text_width(dc: usize, units: &[u16]) -> Option<i32> {
    let mut size = rtl::gdi::Size::default();
    // SAFETY: gdi32 reads the units and writes the SIZE into the local.
    let done =
        unsafe { raw::GetTextExtentPointW(dc, units.as_ptr(), units.len() as i32, &raw mut size) };
    (done != 0).then_some(size.cx)
}

/// GetTextMetricsW: `dc`'s font's metrics; none when gdi32 could not say.
pub fn text_metrics(dc: usize) -> Option<rtl::gdi::TextMetricW> {
    let mut metric = rtl::gdi::TextMetricW::default();
    // SAFETY: gdi32 writes the structure into the local.
    let done = unsafe { raw::GetTextMetricsW(dc, &raw mut metric) };
    (done != 0).then_some(metric)
}

/// CreateFontIndirectW: a font as `font` describes it; none when gdi32 could make none.
pub fn create_font(font: &rtl::gdi::LogFontW) -> Option<usize> {
    // SAFETY: gdi32 reads the local structure.
    let made = unsafe { raw::CreateFontIndirectW(font) };
    (made != 0).then_some(made)
}

/// CreateBitmap: a device-dependent bitmap of `width` by `height` at `bpp` bits, its word-aligned
/// rows `bits` (none: zeroed); none when gdi32 could make none.
pub fn create_bitmap(width: i32, height: i32, bpp: u32, bits: Option<&[u8]>) -> Option<usize> {
    let bits = bits.map_or(core::ptr::null(), <[u8]>::as_ptr);
    // SAFETY: gdi32 reads the rows, which hold the bitmap's (the caller's sizes), for the call.
    let made = unsafe { raw::CreateBitmap(width, height, 1, bpp, bits) };
    (made != 0).then_some(made)
}

/// CreateCompatibleBitmap: a bitmap of `dc`'s format; none when gdi32 could make none.
pub fn create_compatible_bitmap(dc: usize, width: i32, height: i32) -> Option<usize> {
    // SAFETY: no pointers.
    let made = unsafe { raw::CreateCompatibleBitmap(dc, width, height) };
    (made != 0).then_some(made)
}

/// CreateCompatibleDC: a memory DC; none when gdi32 could make none.
pub fn create_compatible_dc(dc: usize) -> Option<usize> {
    // SAFETY: no pointers.
    let made = unsafe { raw::CreateCompatibleDC(dc) };
    (made != 0).then_some(made)
}

/// DeleteDC: `dc` deleted (a memory DC, or one of the GetDC family's); false when it named none.
pub fn delete_dc(dc: usize) -> bool {
    // SAFETY: no pointers.
    unsafe { raw::DeleteDC(dc) != 0 }
}

/// CreateDIBitmap with CBM_INIT: a device-dependent bitmap of `dc`'s format, its pixels the DIB's
/// (`info` its BITMAPINFO, `bits` its rows); none when gdi32 could make none.
pub fn create_di_bitmap(dc: usize, info: &[u8], bits: &[u8]) -> Option<usize> {
    const CBM_INIT: u32 = 4;
    // SAFETY: gdi32 reads the header, the table and the rows, ours for the call.
    let made = unsafe {
        raw::CreateDIBitmap(dc, info.as_ptr(), CBM_INIT, bits.as_ptr(), info.as_ptr(), 0)
    };
    (made != 0).then_some(made)
}

/// CreateDIBSection of the BITMAPINFO `info` (DIB_RGB_COLORS): the section and its bits' address;
/// none when gdi32 could make none.
pub fn create_dib_section(info: &[u8]) -> Option<(usize, usize)> {
    let mut bits = 0usize;
    // SAFETY: gdi32 reads the header and the table, ours for the call, and writes the address
    // into the local.
    let made = unsafe { raw::CreateDIBSection(0, info.as_ptr(), 0, &raw mut bits, 0, 0) };
    (made != 0 && bits != 0).then_some((made, bits))
}

/// GetStockObject: stock object `index`'s handle (0 for none).
pub fn stock_object(index: u32) -> usize {
    // SAFETY: no pointers.
    unsafe { raw::GetStockObject(index as i32) }
}

/// SetBkMode: `dc`'s background mode (TRANSPARENT or OPAQUE) set, the previous one answered.
pub fn set_bk_mode(dc: usize, mode: u32) -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::SetBkMode(dc, mode as i32) as u32 }
}

/// GetBkMode: `dc`'s background mode (TRANSPARENT or OPAQUE; 0 for a DC gdi32 refuses).
pub fn bk_mode(dc: usize) -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::GetBkMode(dc) as u32 }
}

/// BitBlt: the `width` by `height` pixels of `source` at (`source_x`, `source_y`) combined into
/// `dc`'s at (`x`, `y`) by `rop`; whether they were.
pub fn bit_blt(
    dc: usize,
    (x, y): (i32, i32),
    (width, height): (i32, i32),
    source: usize,
    (source_x, source_y): (i32, i32),
    rop: u32,
) -> bool {
    // SAFETY: no pointers.
    unsafe { raw::BitBlt(dc, x, y, width, height, source, source_x, source_y, rop) != 0 }
}

/// GetObjectW of a bitmap: its width and height; none for a handle naming no bitmap.
pub fn bitmap_size(bitmap: usize) -> Option<(i32, i32)> {
    // BITMAP: bmType, bmWidth, bmHeight, bmWidthBytes, bmPlanes and bmBitsPixel, bmBits.
    let mut info = [0u8; 24];
    // SAFETY: gdi32 writes at most the buffer's size into the local.
    let written = unsafe { raw::GetObjectW(bitmap, info.len() as i32, info.as_mut_ptr()) };
    let field =
        |at: usize| i32::from_le_bytes([info[at], info[at + 1], info[at + 2], info[at + 3]]);
    (written as usize == info.len()).then(|| (field(4), field(8)))
}

/// GetCurrentObject's OBJ_FONT: the font selected into `dc` (0 for a DC gdi32 refuses).
pub fn current_font(dc: usize) -> usize {
    const OBJ_FONT: u32 = 6;
    // SAFETY: no pointers.
    unsafe { raw::GetCurrentObject(dc, OBJ_FONT) }
}

/// The DrawStateProc `proc` the program handed DrawState, called with the DC it draws into, its
/// data and the image's size: its answer.
pub fn call_draw_state_procedure(
    proc: u32,
    dc: usize,
    data: (usize, usize),
    size: (i32, i32),
) -> u32 {
    // SAFETY: `proc` is the program's own callback, handed to DrawState for this.
    unsafe { raw::call_draw_state_procedure(proc, dc, data.0, data.1, size.0, size.1) }
}

/// The OutputProc `proc` the program handed GrayString, called with the DC it draws into, its data
/// and count: its answer.
pub fn call_gray_string_procedure(proc: u32, dc: usize, data: usize, count: i32) -> u32 {
    // SAFETY: `proc` is the program's own callback, handed to GrayString for this.
    unsafe { raw::call_gray_string_procedure(proc, dc, data, count) }
}

/// GetViewportOrgEx: `dc`'s viewport origin; none for a DC gdi32 refuses.
pub fn viewport_origin(dc: usize) -> Option<(i32, i32)> {
    let mut origin = rtl::user::Point::default();
    // SAFETY: gdi32 writes the POINT into the local.
    let done = unsafe { raw::GetViewportOrgEx(dc, &raw mut origin) };
    (done != 0).then_some((origin.x, origin.y))
}

/// SetViewportOrgEx: `dc`'s viewport origin set to (`x`, `y`); whether it was.
pub fn set_viewport_origin(dc: usize, (x, y): (i32, i32)) -> bool {
    // SAFETY: no previous origin asked for.
    unsafe { raw::SetViewportOrgEx(dc, x, y, core::ptr::null_mut()) != 0 }
}

/// SetStretchBltMode: `dc`'s stretch mode set, the previous one answered.
pub fn set_stretch_blt_mode(dc: usize, mode: u32) -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::SetStretchBltMode(dc, mode as i32) as u32 }
}

/// StretchDIBits (DIB_RGB_COLORS): the whole DIB of the BITMAPINFO `info` and rows `bits`, `size`
/// large, stretched onto `dc`'s rectangle `to` by `rop`; whether it was drawn.
pub fn stretch_di_bits(
    dc: usize,
    to: (i32, i32, i32, i32),
    size: (i32, i32),
    bits: &[u8],
    info: &[u8],
    rop: u32,
) -> bool {
    let (x, y, width, height) = to;
    // SAFETY: gdi32 reads the header, the table and the rows, ours for the call, which hold the
    // DIB the header describes (the callers' contract with their own buffers).
    let drawn = unsafe {
        raw::StretchDIBits(
            dc,
            x,
            y,
            width,
            height,
            0,
            0,
            size.0,
            size.1,
            bits.as_ptr(),
            info.as_ptr(),
            0,
            rop,
        )
    };
    drawn != 0
}

/// GetDIBits (DIB_RGB_COLORS): the first `lines` rows of `bitmap` as the DIB `info` describes
/// (its color table written), into `bits`; the rows written.
pub fn get_di_bits(dc: usize, bitmap: usize, lines: u32, bits: &mut [u8], info: &mut [u8]) -> i32 {
    // SAFETY: gdi32 writes at most the rows the header describes (the caller sized `bits` for
    // them) and the header's table into `info`, which holds it.
    unsafe {
        raw::GetDIBits(
            dc,
            bitmap,
            0,
            lines,
            bits.as_mut_ptr(),
            info.as_mut_ptr(),
            0,
        )
    }
}
