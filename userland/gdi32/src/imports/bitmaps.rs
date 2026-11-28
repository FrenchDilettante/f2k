//! win32k's memory DCs, bitmaps, blits and pattern brushes.

use rtl::status::{checked, written, NtStatus};

use super::raw;

/// NtGdiCreateCompatibleDC: a memory DC compatible with `dc` (0: the screen), its handle.
pub fn create_compatible_dc(dc: usize) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|memory_dc| unsafe { raw::NtGdiCreateCompatibleDC(dc, memory_dc) })
}

/// NtGdiCreateBitmap: a bitmap object `desc` describes (its pixels in this process's memory), its
/// handle.
pub fn create_bitmap(desc: &rtl::dib::BitmapDesc) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the local description through its fault-tolerant copies, and writes
    // the handle into the local.
    written(|bitmap| unsafe { raw::NtGdiCreateBitmap(desc, bitmap) })
}

/// NtGdiSelectBitmap: `bitmap` selected into the memory DC `dc`, the bitmap it replaces answered
/// (0: another DC holds it).
pub fn select_bitmap(dc: usize, bitmap: usize) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the previous bitmap into the local.
    written(|previous| unsafe { raw::NtGdiSelectBitmap(dc, bitmap, previous) })
}

/// NtGdiBitBlt: the rectangle at (`x`, `y`), `width` by `height`, of `dc` combined with the one
/// of its size at (`source_x`, `source_y`) of `source` and the DC's brush by the raster operation
/// `rop`.
pub fn bit_blt(
    dc: usize,
    (x, y, width, height): (i32, i32, i32, i32),
    source: usize,
    (source_x, source_y): (i32, i32),
    rop: u32,
) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtGdiBitBlt(dc, x, y, width, height, source, source_x, source_y, rop) })
}

/// NtGdiStretchBlt: the rectangle at (`x`, `y`), `width` by `height`, of `dc` combined with the
/// one at (`source_x`, `source_y`), `source_width` by `source_height`, of `source` (stretched)
/// and the DC's brush by the raster operation `rop`.
#[allow(clippy::too_many_arguments)]
pub fn stretch_blt(
    dc: usize,
    (x, y, width, height): (i32, i32, i32, i32),
    source: usize,
    (source_x, source_y, source_width, source_height): (i32, i32, i32, i32),
    rop: u32,
) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe {
        raw::NtGdiStretchBlt(
            dc,
            x,
            y,
            width,
            height,
            source,
            source_x,
            source_y,
            source_width,
            source_height,
            rop,
        )
    })
}

/// NtGdiCreatePatternBrushInternal: a pattern brush of `bitmap`'s pixels, its handle.
pub fn create_pattern_brush(bitmap: usize) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|brush| unsafe { raw::NtGdiCreatePatternBrushInternal(bitmap, brush) })
}
