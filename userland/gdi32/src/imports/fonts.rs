//! win32k's fonts: loading font files, font objects, their metrics, widths, data and outlines,
//! and the faces' enumeration.

use rtl::gdi::{Abc, FontEnumRecord, LogFontW};
use rtl::status::{checked, written, NtStatus};

use super::{raw, Caller, OpenFile};

/// NtGdiAddFontResourceW: a load of the open font file `file` (FR_PRIVATE in `flags`: the
/// process's alone), the faces it holds.
pub fn add_font_resource(file: &OpenFile, flags: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the count into the local.
    written(|faces| unsafe { raw::NtGdiAddFontResourceW(file.handle(), flags, faces) })
}

/// NtGdiRemoveFontResourceW: a load of the open font file `file` removed; whether there was one.
pub fn remove_font_resource(file: &OpenFile, flags: u32) -> Result<bool, NtStatus> {
    // SAFETY: the service writes the answer into the local.
    written(|removed| unsafe { raw::NtGdiRemoveFontResourceW(file.handle(), flags, removed) })
        .map(|removed: u32| removed != 0)
}

/// NtGdiHfontCreate: a font object of the LOGFONTW at `log_font`, its handle.
pub fn create_font(log_font: Caller) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the LOGFONTW through its fault-tolerant copies, and writes the
    // handle into the local.
    written(|font| unsafe { raw::NtGdiHfontCreate(log_font.0 as *const LogFontW, font) })
}

/// NtGdiExtGetObjectW: the first `count` bytes of the font object `object`'s LOGFONTW into
/// `buffer` (none: its size alone), the bytes answered.
pub fn object(object: usize, count: u32, buffer: Caller) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes at most `count` bytes at `buffer` through its fault-tolerant
    // copies, and the size into the local.
    written(|size| unsafe { raw::NtGdiExtGetObjectW(object, count, buffer.0 as *mut u8, size) })
}

/// NtGdiGetTextFaceW: `dc`'s font's face name, at most `count` units with its terminator, into
/// `buffer` (none: its length alone); the units answered.
pub fn text_face(dc: usize, count: u32, buffer: Caller) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes at most `count` units at `buffer`, and the length into the local.
    written(|length| unsafe { raw::NtGdiGetTextFaceW(dc, count, buffer.0 as *mut u16, length) })
}

/// NtGdiGetOutlineTextMetricsInternalW: `dc`'s font's OUTLINETEXTMETRICW and its names, at most
/// `size` bytes of them into `buffer` (none: their size alone); the bytes answered (0: no
/// outline font).
pub fn outline_text_metrics(dc: usize, size: u32, buffer: Caller) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes at most `size` bytes at `buffer`, and the size into the local.
    written(|needed| unsafe {
        raw::NtGdiGetOutlineTextMetricsInternalW(dc, size, buffer.0 as *mut u8, needed)
    })
}

/// NtGdiGetCharWidthW: `count` characters' advances (from `first`, or the units at `characters`)
/// into the INTs at `widths`.
pub fn char_widths(
    dc: usize,
    first: u32,
    count: u32,
    characters: Caller,
    widths: Caller,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the characters and writes the widths through its fault-tolerant
    // copies.
    checked(unsafe {
        raw::NtGdiGetCharWidthW(
            dc,
            first,
            count,
            characters.0 as *const u16,
            widths.0 as *mut i32,
        )
    })
}

/// NtGdiGetCharABCWidthsW: `count` characters' ABC spacing (from `first`, or the units at
/// `characters`) into the ABCs at `abc`.
pub fn char_abc_widths(
    dc: usize,
    first: u32,
    count: u32,
    characters: Caller,
    abc: Caller,
) -> Result<(), NtStatus> {
    // SAFETY: as for `char_widths`.
    checked(unsafe {
        raw::NtGdiGetCharABCWidthsW(
            dc,
            first,
            count,
            characters.0 as *const u16,
            abc.0 as *mut Abc,
        )
    })
}

/// NtGdiGetFontData: GetFontData's answer (GDI_ERROR included), the bytes into `buffer`.
pub fn font_data(
    dc: usize,
    table: u32,
    offset: u32,
    buffer: Caller,
    count: u32,
) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes at most `count` bytes at `buffer`, and the answer into the local.
    written(|answer| unsafe {
        raw::NtGdiGetFontData(dc, table, offset, buffer.0 as *mut u8, count, answer)
    })
}

/// NtGdiGetGlyphOutline: GetGlyphOutlineW's answer (GDI_ERROR included), the GLYPHMETRICS into
/// `metrics` and the bitmap into `buffer`.
pub fn glyph_outline(
    dc: usize,
    character: u32,
    format: u32,
    metrics: Caller,
    size: u32,
    buffer: Caller,
) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the metrics and at most `size` bytes at `buffer` through its
    // fault-tolerant copies, and the answer into the local.
    written(|answer| unsafe {
        raw::NtGdiGetGlyphOutline(
            dc,
            character,
            format,
            metrics.0 as *mut u8,
            size,
            buffer.0 as *mut u8,
            answer,
        )
    })
}

/// NtGdiEnumFontChunk: the enumeration's `index`th face (of those named by the face name at
/// `face`, every face for none) into `record`; none past the last.
pub fn enum_font(
    dc: usize,
    face: Option<&[u16; rtl::gdi::LF_FACESIZE]>,
    char_set: u8,
    flags: u32,
    index: u32,
    record: &mut FontEnumRecord,
) -> Result<bool, NtStatus> {
    let face = face.map_or(core::ptr::null(), |face| face.as_ptr());
    // SAFETY: the kernel reads the face name and writes the record, both ours, before the call
    // returns.
    let status =
        unsafe { raw::NtGdiEnumFontChunk(dc, face, char_set as u32, flags, index, record) };
    if status == rtl::status::STATUS_NO_MORE_ENTRIES {
        return Ok(false);
    }
    checked(status)?;
    Ok(true)
}
