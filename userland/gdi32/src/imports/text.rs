//! win32k's text services: drawing, metrics, extents, glyph indices and the character set.

use rtl::gdi::{FontSignature, Size, TextMetricW};
use rtl::status::{checked, written, NtStatus};

use super::{raw, Caller};

/// NtGdiExtTextOutW: `count` UTF-16 units at `string` drawn into `dc` at (`x`, `y`), with
/// ExtTextOut's `options`, its rectangle at `rect` and its advances at `dx` (none for either: a
/// null address).
#[allow(clippy::too_many_arguments)]
pub fn ext_text_out(
    dc: usize,
    x: i32,
    y: i32,
    options: u32,
    rect: Caller,
    string: Caller,
    count: u32,
    dx: Caller,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the rectangle, the string and the advances through its
    // fault-tolerant copies, before the call returns; it writes no memory.
    checked(unsafe {
        raw::NtGdiExtTextOutW(
            dc,
            x,
            y,
            options,
            rect.0 as *const _,
            string.0 as *const u16,
            count,
            dx.0 as *const i32,
        )
    })
}

/// NtGdiGetTextMetricsW: `dc`'s font's TEXTMETRICW, into the structure at `metric`.
pub fn text_metrics(dc: usize, metric: Caller) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the structure through its fault-tolerant copies.
    checked(unsafe { raw::NtGdiGetTextMetricsW(dc, metric.0 as *mut TextMetricW) })
}

/// NtGdiGetTextExtent: the SIZE of `count` UTF-16 units at `string` in `dc`'s font (glyph indices
/// with GTEEFL_INDICES in `flags`), into the structure at `size`.
pub fn text_extent(
    dc: usize,
    string: Caller,
    count: u32,
    size: Caller,
    flags: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the string and writes the SIZE through its fault-tolerant copies.
    checked(unsafe {
        raw::NtGdiGetTextExtent(
            dc,
            string.0 as *const u16,
            count,
            size.0 as *mut Size,
            flags,
        )
    })
}

/// NtGdiGetTextExtentExW: the SIZE of `count` UTF-16 units at `string` in `dc`'s font (glyph
/// indices with GTEEFL_INDICES in `flags`) into the structure at `size`, each one's partial extent
/// into the array at `dx` and how many are within `max` into the u32 at `fit` (either null for
/// none).
#[allow(clippy::too_many_arguments)]
pub fn text_extent_ex(
    dc: usize,
    string: Caller,
    count: u32,
    max: u32,
    fit: Caller,
    dx: Caller,
    size: Caller,
    flags: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the string and writes the fit, the extents and the SIZE through
    // its fault-tolerant copies.
    checked(unsafe {
        raw::NtGdiGetTextExtentExW(
            dc,
            string.0 as *const u16,
            count,
            max,
            fit.0 as *mut u32,
            dx.0 as *mut i32,
            size.0 as *mut Size,
            flags,
        )
    })
}

/// NtGdiGetGlyphIndicesW: the glyph index of each of `count` UTF-16 units at `string` in `dc`'s
/// font into the array at `glyphs` (GetGlyphIndices' `flags`); how many were converted.
pub fn glyph_indices(
    dc: usize,
    string: Caller,
    count: u32,
    glyphs: Caller,
    flags: u32,
) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the string and writes the glyphs through its fault-tolerant
    // copies; the count into the local.
    written(|converted| unsafe {
        raw::NtGdiGetGlyphIndicesW(
            dc,
            string.0 as *const u16,
            count,
            glyphs.0 as *mut u16,
            flags,
            converted,
        )
    })
}

/// NtGdiGetTextCharsetInfo: `dc`'s font's character set, its FONTSIGNATURE into the structure at
/// `signature` (null for none).
pub fn text_charset_info(dc: usize, signature: Caller, flags: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the signature through its fault-tolerant copies, the character
    // set into the local.
    written(|char_set| unsafe {
        raw::NtGdiGetTextCharsetInfo(dc, signature.0 as *mut FontSignature, flags, char_set)
    })
}
