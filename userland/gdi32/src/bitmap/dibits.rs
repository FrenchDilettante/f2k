//! The pixels as DIBs: GetDIBits and SetDIBits over a bitmap's memory, and SetDIBitsToDevice and
//! StretchDIBits drawing a caller's DIB (see the parent module's notes).

use super::*;

/// GetDIBits: see the module notes.
///
/// # Safety
///
/// `info` the caller's BITMAPINFO, its color table's room writable; `bits`, when not null, room
/// for the scan lines asked for.
#[unsafe(export_name = "f2k_export_GetDIBits")]
pub unsafe extern "system" fn get_di_bits(
    _dc: usize,
    bitmap: usize,
    start: u32,
    lines: u32,
    bits: usize,
    info: usize,
    _usage: u32,
) -> i32 {
    if bitmap == 0 || info == 0 {
        return 0;
    }
    let Some(desc) = describe(bitmap) else {
        return 0;
    };
    let header_at = info as *mut BitmapInfoHeader;
    // SAFETY: the caller's header.
    let mut header = unsafe { header_at.read_unaligned() };
    if bits == 0 && header.bit_count == 0 {
        header.width = desc.width;
        header.height = desc.height;
        header.planes = 1;
        header.bit_count = desc.bpp as u16;
        header.compression = if desc.bpp == 32 && !desc.is_dib() {
            BI_BITFIELDS
        } else {
            BI_RGB
        };
        header.size_image = dword_stride(desc.width, desc.bpp) * desc.height as u32;
        header.clr_used = table_size(desc.bpp) as u32;
        header.clr_important = header.clr_used;
        // SAFETY: as above.
        unsafe { header_at.write_unaligned(header) };
        return 1;
    }
    // SAFETY: the caller's BITMAPINFO.
    let Some(dib) = (unsafe { Dib::read(info) }) else {
        return 0;
    };
    let to = Colors {
        masks: dib.masks,
        ..Colors::default_of(dib.bpp())
    };
    // The table: the depth's default one.
    for (index, &rgb) in to.table.iter().take(table_size(dib.bpp())).enumerate() {
        let at = (info + header.size as usize + 4 * index) as *mut [u8; 4];
        // SAFETY: the caller's table's room.
        unsafe { at.write_unaligned(quad_of_rgb(rgb)) };
    }
    header.size_image = dib.stride() * dib.height() as u32;
    header.clr_used = 0;
    // SAFETY: as above.
    unsafe { header_at.write_unaligned(header) };
    if bits == 0 {
        return 1;
    }
    let from = Colors::of_desc(&desc);
    let source = rows_of(&desc);
    let stride = dib.stride() as usize;
    let end = (start as u64 + lines as u64).min(desc.height as u64) as u32;
    let mut done = 0;
    for line in start..end {
        let y = if dib.top_down() {
            line as i32
        } else {
            desc.height - 1 - line as i32
        };
        // SAFETY: the caller's room for this scan line.
        let out = unsafe {
            core::slice::from_raw_parts_mut(
                (bits + stride * (line - start) as usize) as *mut u8,
                stride,
            )
        };
        let row = source.as_deref().map(|rows| {
            let at = desc.row_offset(y) as usize;
            &rows[at..at + desc.stride as usize]
        });
        convert_row(row, &from, out, &to, desc.width.min(dib.header.width), None);
        done += 1;
    }
    done
}

/// One row of `width` pixels from `row` (none: the default bitmap's, all 0) in `from`'s format
/// to `out` in `to`'s: each color to `to`'s nearest pixel, or for a monochrome bitmap's row
/// (`mono`, the DC's background color) 1 for that color and 0 for any other.
fn convert_row(
    row: Option<&[u8]>,
    from: &Colors,
    out: &mut [u8],
    to: &Colors,
    width: i32,
    mono: Option<u32>,
) {
    let (from_format, to_format) = (from.format(), to.format());
    for x in 0..width.max(0) as usize {
        let pixel = row.map_or(0, |row| get_packed(row, x, from.bpp));
        let rgb = from_format.rgb(pixel);
        let value = match mono {
            Some(background) => (rgb == background) as u32,
            None => to_format.pixel(rgb),
        };
        set_packed(out, x, to.bpp, value);
    }
}

/// SetDIBits: see the module notes.
///
/// # Safety
///
/// `bits` holds the scan lines handed, `info` is the caller's BITMAPINFO.
#[unsafe(export_name = "f2k_export_SetDIBits")]
pub unsafe extern "system" fn set_di_bits(
    dc: usize,
    bitmap: usize,
    start: u32,
    lines: u32,
    bits: usize,
    info: usize,
    usage: u32,
) -> i32 {
    if lines == 0 || bits == 0 || bitmap == 0 {
        return 0;
    }
    let Some(desc) = describe(bitmap) else {
        return 0;
    };
    // SAFETY: the caller's BITMAPINFO.
    let Some(dib) = (unsafe { Dib::read(info) }) else {
        return 0;
    };
    // SAFETY: as above, its table.
    let from = unsafe { dib.colors(usage) };
    let to = Colors::of_desc(&desc);
    let mono = desc.is_mono().then(|| {
        let background = imports::dc_dword(dc, DC_BK_COLOR).unwrap_or(DEFAULT_BK_COLOR);
        rgb_of_colorref(background)
    });
    let Some(rows) = rows_of(&desc) else {
        return 0;
    };
    let stride = dib.stride() as usize;
    let end = (start as u64 + lines as u64).min(dib.height() as u64) as u32;
    let mut done = 0;
    for line in start..end {
        let y = if dib.top_down() {
            line as i32
        } else {
            dib.height() - 1 - line as i32
        };
        if y >= desc.height {
            continue;
        }
        // SAFETY: the caller's scan line.
        let row = unsafe {
            core::slice::from_raw_parts(
                (bits + stride * (line - start) as usize) as *const u8,
                stride,
            )
        };
        let at = desc.row_offset(y) as usize;
        let out = &mut rows[at..at + desc.stride as usize];
        convert_row(
            Some(row),
            &from,
            out,
            &to,
            desc.width.min(dib.header.width),
            mono,
        );
        done += 1;
    }
    done
}

/// A memory DC holding a bitmap object over the caller's DIB (`dib`'s `lines` rows at `bits`), for
/// `f` to blit from: its handle; the DC and the object deleted after. None (with the last error)
/// when either could not be made.
fn with_view<R>(dib: &Dib, bits: usize, lines: i32, f: impl FnOnce(usize) -> R) -> Option<R> {
    let view = answered(imports::create_bitmap(&dib.view(bits, lines)))? as usize;
    let Some(dc) = answered(imports::create_compatible_dc(0)) else {
        let _ = imports::delete_object(view);
        return None;
    };
    let dc = dc as usize;
    let answer = answered(imports::select_bitmap(dc, view)).map(|_| f(dc));
    let _ = imports::select_bitmap(dc, DEFAULT_BITMAP as usize);
    let _ = imports::delete_object(dc);
    let _ = imports::delete_object(view);
    answer
}

/// SetDIBitsToDevice: the DIB's scan lines `start` to `start + lines` (bottom-up: from the bottom)
/// that the rectangle at (`x_src`, `y_src`) of the DIB (from its bottom left, for a bottom-up one)
/// covers, drawn at (`x`, `y`); see the module notes for the answer.
///
/// # Safety
///
/// `bits` holds the scan lines handed, `info` is the caller's BITMAPINFO.
#[unsafe(export_name = "f2k_export_SetDIBitsToDevice")]
pub unsafe extern "system" fn set_di_bits_to_device(
    dc: usize,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    x_src: i32,
    y_src: i32,
    start: u32,
    lines: u32,
    bits: usize,
    info: usize,
    _usage: u32,
) -> i32 {
    if lines == 0 || bits == 0 {
        return 0;
    }
    // SAFETY: the caller's BITMAPINFO.
    let Some(dib) = (unsafe { Dib::read(info) }) else {
        return 0;
    };
    let (width, height) = (width as i32, height as i32);
    let (start, lines) = (start as i32, lines as i32);
    let first = y_src.max(start);
    let end = y_src
        .saturating_add(height)
        .min(start.saturating_add(lines));
    if end <= first {
        return 0;
    }
    let (to_y, from_y) = if dib.top_down() {
        (y + first - y_src, first - start)
    } else {
        (y + y_src + height - end, start + lines - end)
    };
    let drawn = with_view(&dib, bits, lines, |source| {
        answered(imports::bit_blt(
            dc,
            (x, to_y, width, end - first),
            source,
            (x_src, from_y),
            SRCCOPY,
        ))
    });
    match drawn {
        Some(Some(())) => end - start,
        _ => 0,
    }
}

/// StretchDIBits: the DIB's rectangle at (`x_src`, `y_src`) (from its bottom left, for a bottom-up
/// one), `src_width` by `src_height`, stretched onto the DC's at (`x`, `y`), `width` by `height`,
/// by the raster operation; the DIB's height answered (0 with the last error when nothing was
/// drawn).
///
/// # Safety
///
/// `bits` holds the DIB's rows, `info` is the caller's BITMAPINFO.
#[unsafe(export_name = "f2k_export_StretchDIBits")]
pub unsafe extern "system" fn stretch_di_bits(
    dc: usize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    x_src: i32,
    y_src: i32,
    src_width: i32,
    src_height: i32,
    bits: usize,
    info: usize,
    _usage: u32,
    rop: u32,
) -> i32 {
    if bits == 0 {
        return 0;
    }
    // SAFETY: the caller's BITMAPINFO.
    let Some(dib) = (unsafe { Dib::read(info) }) else {
        return 0;
    };
    let rows = dib.height();
    let from_y = if dib.top_down() {
        y_src
    } else {
        rows - y_src - src_height
    };
    let drawn = with_view(&dib, bits, rows, |source| {
        answered(imports::stretch_blt(
            dc,
            (x, y, width, height),
            source,
            (x_src, from_y, src_width, src_height),
            rop,
        ))
    });
    match drawn {
        Some(Some(())) => rows,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors(bpp: u32, table: &[u32]) -> Colors {
        let mut colors = Colors::default_of(bpp);
        colors.table[..table.len()].copy_from_slice(table);
        colors
    }

    /// GetDIBits' conversions of the dibits capture's 32-bit row: as 16 (5-5-5), 8 (the system
    /// palette), 4 (the VGA's) and 1 bit (black and white).
    #[test]
    fn rows_convert_to_each_depth() {
        let top = [0xFF0000u32, 0x00FF00, 0x0000FF, 0xFFFFFF];
        let bottom = [0x000000u32, 0x808080, 0xC0C0C0, 0x800000];
        let row_of = |pixels: &[u32]| {
            pixels
                .iter()
                .flat_map(|pixel| pixel.to_le_bytes())
                .collect::<std::vec::Vec<u8>>()
        };
        let from = Colors::default_of(32);
        let run = |pixels: &[u32], bpp: u32| {
            let mut out = std::vec![0u8; 8];
            let row = row_of(pixels);
            convert_row(
                Some(&row),
                &from,
                &mut out,
                &Colors::default_of(bpp),
                4,
                None,
            );
            out
        };
        assert_eq!(
            run(&top, 16),
            [0x00, 0x7C, 0xE0, 0x03, 0x1F, 0x00, 0xFF, 0x7F]
        );
        assert_eq!(
            run(&bottom, 16),
            [0x00, 0x00, 0x10, 0x42, 0x18, 0x63, 0x00, 0x40]
        );
        assert_eq!(run(&top, 8)[..4], [0xF9, 0xFA, 0xFC, 0xFF]);
        assert_eq!(run(&bottom, 8)[..4], [0x00, 0xA4, 0x07, 0x01]);
        assert_eq!(run(&top, 4)[..2], [0x9A, 0xCF]);
        assert_eq!(run(&bottom, 4)[..2], [0x07, 0x81]);
        assert_eq!(run(&top, 1)[0], 0x10);
        assert_eq!(run(&bottom, 1)[0], 0x60);
    }

    /// SetDIBits into a monochrome bitmap: only the DC's background color (white) is 1.
    #[test]
    fn colors_go_to_monochrome_by_the_background() {
        let pixels = [
            0xFFFFFFu32,
            0x000000,
            0xFF0000,
            0x00FF00,
            0x0000FF,
            0x808080,
            0xC0C0C0,
            0x00FFFF,
        ];
        let row: std::vec::Vec<u8> = pixels
            .iter()
            .flat_map(|pixel| pixel.to_le_bytes())
            .collect();
        let mut out = [0u8; 2];
        convert_row(
            Some(&row),
            &Colors::default_of(32),
            &mut out,
            &Colors::default_of(1),
            8,
            Some(0xFFFFFF),
        );
        assert_eq!(out[0], 0x80);
    }

    /// An 8-bit DIB's table colors a 32-bit row: the dibits capture's navy, olive, teal, purple.
    #[test]
    fn a_tables_colors_convert() {
        let from = colors(8, &[0x000080, 0x808000, 0x008080, 0x800080]);
        let mut out = [0u8; 16];
        convert_row(
            Some(&[0, 1, 2, 3]),
            &from,
            &mut out,
            &Colors::default_of(32),
            4,
            None,
        );
        assert_eq!(
            out,
            [0x80, 0, 0, 0, 0, 0x80, 0x80, 0, 0x80, 0x80, 0, 0, 0x80, 0, 0x80, 0]
        );
        let mut out = [0u8; 4];
        convert_row(None, &from, &mut out, &Colors::default_of(32), 1, None);
        assert_eq!(
            out,
            [0x80, 0, 0, 0],
            "the default bitmap's 0: the table's first"
        );
    }
}
