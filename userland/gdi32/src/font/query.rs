//! What a DC's font answers: its face name, its outline metrics, its characters' widths and ABC
//! spacing, its tables' bytes and its glyphs, each over the kernel's service.

use super::*;

/// GetGlyphOutline's GGO_GLYPH_INDEX.
const GGO_GLYPH_INDEX: u32 = 0x80;

/// The identity MAT2: eM11 and eM22 1.0 (a FIXED is a 16-bit fraction under a 16-bit value).
const IDENTITY: [u32; 4] = [0x0001_0000, 0, 0, 0x0001_0000];

// --- What the DC's font answers ------------------------------------------------------------------

/// GetTextFaceW: the DC's font's face name, at most `count` units with its terminator, into
/// `buffer`; the units written (the name's length and its terminator for no buffer); 0 with the
/// last error for a DC that is none or a negative count.
#[unsafe(export_name = "f2k_export_GetTextFaceW")]
pub extern "system" fn get_text_face_w(dc: usize, count: i32, buffer: *mut u16) -> i32 {
    if count < 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let count = if buffer.is_null() { 0 } else { count as u32 };
    answered(imports::text_face(dc, count, Caller(buffer as usize)))
        .map_or(0, |length| length as i32)
}

/// GetTextFaceA: the face name converted, at most `count` bytes with its terminator, into
/// `buffer`; the bytes written before the terminator (for no buffer, GetTextFaceW's count, as the
/// capture of Windows 2000 answers it).
///
/// # Safety
///
/// The caller's buffer of `count` bytes (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_GetTextFaceA")]
pub unsafe extern "system" fn get_text_face_a(dc: usize, count: i32, buffer: *mut u8) -> i32 {
    if count < 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let mut units = [0u16; LF_FACESIZE];
    let Some(length) = answered(imports::text_face(
        dc,
        LF_FACESIZE as u32,
        Caller::of_mut(&mut units),
    )) else {
        return 0;
    };
    if buffer.is_null() {
        return length as i32;
    }
    if count == 0 {
        return 0;
    }
    let name = &units[..(length as usize).saturating_sub(1)];
    let mut bytes = [0u8; 2 * LF_FACESIZE];
    let written = imports::unicode_to_multi_byte(&mut bytes, name).min(count as usize - 1);
    bytes[written] = 0;
    // SAFETY: the caller's buffer of `count` bytes, `written` + 1 of them written.
    let mut out = unsafe { OutBuf::new(buffer, written + 1) };
    out.put(&bytes[..=written]);
    written as i32
}

/// GetOutlineTextMetricsW: the DC's TrueType font's OUTLINETEXTMETRICW and its names, at most
/// `size` bytes of them into `metric`, the bytes written (their size for no buffer); 0 for the
/// built-in font, and with the last error for a DC that is none.
#[unsafe(export_name = "f2k_export_GetOutlineTextMetricsW")]
pub extern "system" fn get_outline_text_metrics_w(dc: usize, size: u32, metric: usize) -> u32 {
    let size = if metric == 0 { 0 } else { size };
    answered(imports::outline_text_metrics(dc, size, Caller(metric))).unwrap_or(0)
}

/// The room GetOutlineTextMetricsW's answer takes at most: the structure and four names of 64
/// units with their terminators.
const OUTLINE_W: usize = 216 + 4 * 2 * 64;

/// GetOutlineTextMetricsA: GetOutlineTextMetricsW's answer converted: OUTLINETEXTMETRICA, its
/// TEXTMETRICA as GetTextMetricsA's, its names in the ANSI code page after it.
///
/// # Safety
///
/// The caller's buffer of `size` bytes (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_GetOutlineTextMetricsA")]
pub unsafe extern "system" fn get_outline_text_metrics_a(
    dc: usize,
    size: u32,
    metric: *mut u8,
) -> u32 {
    let mut wide = [0u32; OUTLINE_W / 4];
    let Some(got) = answered(imports::outline_text_metrics(
        dc,
        OUTLINE_W as u32,
        Caller::of_mut(&mut wide),
    )) else {
        return 0;
    };
    let bytes = &wide.as_bytes()[..(got as usize).min(OUTLINE_W)];
    let Some(outline) = OutlineTextMetricW::from_bytes(bytes) else {
        return 0;
    };
    let mut narrow = [0u8; 212 + 4 * 2 * 64];
    let mut fields = outline.fields;
    let mut at = size_of::<OutlineTextMetricA>();
    let names = [
        &mut fields.family_name,
        &mut fields.face_name,
        &mut fields.style_name,
        &mut fields.full_name,
    ];
    for offset in names {
        let start = *offset as usize;
        let name = bytes.get(start..).unwrap_or(&[]);
        let mut units = [0u16; 64];
        let mut length = 0;
        for &pair in name.as_chunks::<2>().0.iter().take(63) {
            let unit = u16::from_le_bytes(pair);
            if unit == 0 {
                break;
            }
            units[length] = unit;
            length += 1;
        }
        let written = imports::unicode_to_multi_byte(&mut narrow[at..at + 127], &units[..length]);
        narrow[at + written] = 0;
        *offset = at as u32;
        at += written + 1;
    }
    let head = OutlineTextMetricA {
        size: at as u32,
        text_metrics: narrow_truetype_metric(&outline.text_metrics),
        filler: 0,
        panose: outline.panose,
        padding: 0,
        fields,
    };
    narrow[..size_of::<OutlineTextMetricA>()].copy_from_slice(head.as_bytes());
    if metric.is_null() || size == 0 {
        return at as u32;
    }
    let length = at.min(size as usize);
    // SAFETY: the caller's buffer of `size` bytes, `length` of them written.
    let mut out = unsafe { OutBuf::new(metric, length) };
    out.put(&narrow[..length]);
    length as u32
}

/// The characters of the narrow range `first` to `last`, converted to their wide forms into
/// `units`; none for a range that is empty or reaches past a byte.
fn narrow_range(first: u32, last: u32, units: &mut [u16; 256]) -> Option<&[u16]> {
    if last < first || last > 0xFF {
        return None;
    }
    let bytes: [u8; 256] = core::array::from_fn(|index| index as u8);
    let length = imports::multi_byte_to_unicode(units, &bytes[first as usize..=last as usize]);
    Some(&units[..length])
}

/// GetCharWidth32W: the advances of the characters `first` to `last` into `widths`; FALSE with
/// ERROR_INVALID_PARAMETER for a range that runs backwards or no buffer, with the last error for
/// a DC that is none.
#[unsafe(export_name = "f2k_export_GetCharWidth32W")]
pub extern "system" fn get_char_width32_w(dc: usize, first: u32, last: u32, widths: usize) -> u32 {
    if last < first || widths == 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    answered(imports::char_widths(
        dc,
        first,
        last - first + 1,
        Caller::NONE,
        Caller(widths),
    ))
    .map_or(0, |()| 1)
}

/// GetCharWidth32A: the advances of the ANSI characters `first` to `last` (each converted to its
/// wide form).
#[unsafe(export_name = "f2k_export_GetCharWidth32A")]
pub extern "system" fn get_char_width32_a(dc: usize, first: u32, last: u32, widths: usize) -> u32 {
    let mut units = [0u16; 256];
    let Some(units) = narrow_range(first, last, &mut units).filter(|_| widths != 0) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let count = units.len() as u32;
    answered(imports::char_widths(
        dc,
        0,
        count,
        Caller(units.as_ptr() as usize),
        Caller(widths),
    ))
    .map_or(0, |()| 1)
}

/// GetCharABCWidthsW: the ABC spacing of the characters `first` to `last` into `abc`; FALSE
/// with the last error for the built-in font (it has none) or a DC that is none.
#[unsafe(export_name = "f2k_export_GetCharABCWidthsW")]
pub extern "system" fn get_char_abc_widths_w(dc: usize, first: u32, last: u32, abc: usize) -> u32 {
    if last < first || abc == 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    answered(imports::char_abc_widths(
        dc,
        first,
        last - first + 1,
        Caller::NONE,
        Caller(abc),
    ))
    .map_or(0, |()| 1)
}

/// GetCharABCWidthsA: the ABC spacing of the ANSI characters `first` to `last`.
#[unsafe(export_name = "f2k_export_GetCharABCWidthsA")]
pub extern "system" fn get_char_abc_widths_a(dc: usize, first: u32, last: u32, abc: usize) -> u32 {
    let mut units = [0u16; 256];
    let Some(units) = narrow_range(first, last, &mut units).filter(|_| abc != 0) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let count = units.len() as u32;
    answered(imports::char_abc_widths(
        dc,
        0,
        count,
        Caller(units.as_ptr() as usize),
        Caller(abc),
    ))
    .map_or(0, |()| 1)
}

/// GetFontData: the bytes of the DC's TrueType font's table `table` (0: the whole file) from
/// `offset`, at most `size` of them into `buffer`, their number (the table's size for no buffer);
/// GDI_ERROR for a table the font lacks, an offset past its end or the built-in font (the last
/// error left), and with the last error for a DC that is none.
#[unsafe(export_name = "f2k_export_GetFontData")]
pub extern "system" fn get_font_data(
    dc: usize,
    table: u32,
    offset: u32,
    buffer: usize,
    size: u32,
) -> u32 {
    answered(imports::font_data(dc, table, offset, Caller(buffer), size)).unwrap_or(GDI_ERROR)
}

/// GetGlyphOutlineW: GGO_METRICS (the glyph's GLYPHMETRICS, its cached size answered) or
/// GGO_BITMAP (its monochrome bitmap's rows too, their size answered) of character `character`
/// (or glyph, with GGO_GLYPH_INDEX) of the DC's TrueType font, under the identity matrix;
/// GDI_ERROR for the built-in font or a buffer too small, with ERROR_INVALID_PARAMETER for no
/// GLYPHMETRICS. Another format, or another matrix, goes to the stub routine.
///
/// # Safety
///
/// The caller's MAT2 (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_GetGlyphOutlineW")]
pub unsafe extern "system" fn get_glyph_outline_w(
    dc: usize,
    character: u32,
    format: u32,
    metrics: usize,
    size: u32,
    buffer: usize,
    matrix: *const [u32; 4],
) -> u32 {
    // SAFETY: the caller's matrix, or null.
    let matrix = unsafe { In::optional(matrix) }.map(|matrix| matrix.read());
    let kind = format & !GGO_GLYPH_INDEX;
    if matrix != Some(IDENTITY) || (kind != GGO_METRICS && kind != GGO_BITMAP) {
        let args = [
            dc as u64,
            character as u64,
            format as u64,
            metrics as u64,
            size as u64,
            buffer as u64,
            matrix.map_or(0, |_| 1),
        ];
        // SAFETY: the arguments as GetGlyphOutlineW's kinds read them (no string).
        return unsafe {
            stub::stubbed(
                &crate::spec::GetGlyphOutlineW,
                "outlines and transformed glyphs not yet implemented",
                &args,
            )
        };
    }
    if metrics == 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(GDI_ERROR);
    }
    answered(imports::glyph_outline(
        dc,
        character,
        format,
        Caller(metrics),
        size,
        Caller(buffer),
    ))
    .unwrap_or(GDI_ERROR)
}

/// GetGlyphOutlineA: an ANSI character converted to its wide form (a glyph index as it is), then
/// GetGlyphOutlineW's answer.
///
/// # Safety
///
/// As GetGlyphOutlineW's.
#[unsafe(export_name = "f2k_export_GetGlyphOutlineA")]
pub unsafe extern "system" fn get_glyph_outline_a(
    dc: usize,
    character: u32,
    format: u32,
    metrics: usize,
    size: u32,
    buffer: usize,
    matrix: *const [u32; 4],
) -> u32 {
    let mut wide = character;
    if format & GGO_GLYPH_INDEX == 0 && character < 0x100 {
        let mut unit = [0u16];
        if imports::multi_byte_to_unicode(&mut unit, &[character as u8]) == 1 {
            wide = unit[0] as u32;
        }
    }
    // SAFETY: the caller's contract, passed on.
    unsafe { get_glyph_outline_w(dc, wide, format, metrics, size, buffer, matrix) }
}

#[cfg(test)]
mod tests {
    use std::string::String;

    use rtl::testing::wide_z;

    use super::*;
    use crate::font::tests::{fonts, last_error, reset};
    use crate::imports::host::{width_of, DC};

    /// The face name's counts, as the capture's create section shows them: W counts units with the
    /// terminator, A counts bytes without it, A with no buffer W's count; a short buffer cut.
    #[test]
    fn face_names_count_as_the_capture() {
        reset();
        let mut lf = LogFontW::zeroed();
        lf.face_name[..10].copy_from_slice(&wide_z("F2K Tahoma")[..10]);
        let font = create_font_indirect_w(&lf);
        assert_ne!(crate::dc::select_object(DC, font), 0);
        let mut units = [0x23u16; 40];
        let mut bytes = [0x23u8; 40];
        assert_eq!(get_text_face_w(DC, 32, units.as_mut_ptr()), 11);
        assert_eq!(&units[..11], &wide_z("F2K Tahoma")[..]);
        // SAFETY: the tests' own buffers.
        unsafe {
            assert_eq!(get_text_face_a(DC, 32, bytes.as_mut_ptr()), 10);
            assert_eq!(&bytes[..11], b"F2K Tahoma\0");
            assert_eq!(get_text_face_a(DC, 0, core::ptr::null_mut()), 11);
            bytes.fill(b'#');
            assert_eq!(get_text_face_a(DC, 4, bytes.as_mut_ptr()), 3);
            assert_eq!(&bytes[..6], b"F2K\0##");
        }
        assert_eq!(get_text_face_w(DC, 0, core::ptr::null_mut()), 11);
        units.fill(u16::from(b'#'));
        assert_eq!(get_text_face_w(DC, 4, units.as_mut_ptr()), 4);
        assert_eq!(&units[..6], &[0x46, 0x32, 0x4B, 0, 0x23, 0x23]);
    }

    /// The narrow ranges reach the kernel as their wide characters (0x80 the euro sign); a range
    /// that runs backwards or past a byte is refused.
    #[test]
    fn narrow_ranges_convert() {
        reset();
        let mut widths = [0i32; 3];
        assert_eq!(
            get_char_width32_a(DC, 0x7F, 0x81, widths.as_mut_ptr() as usize),
            1
        );
        assert_eq!(
            fonts(|fonts| fonts.characters.clone()),
            [0x7F, 0x20AC, 0x81]
        );
        assert_eq!(widths, [width_of(0x7F), width_of(0x20AC), width_of(0x81)]);
        assert_eq!(
            get_char_width32_w(DC, 0x30, 0x32, widths.as_mut_ptr() as usize),
            1
        );
        assert_eq!(widths, [width_of(0x30), width_of(0x31), width_of(0x32)]);
        let mut abc = [Abc::default(); 2];
        assert_eq!(
            get_char_abc_widths_a(DC, 0x41, 0x42, abc.as_mut_ptr() as usize),
            1
        );
        assert_eq!(
            abc[1],
            Abc {
                a: 1,
                b: width_of(0x42) as u32,
                c: -1
            }
        );
        assert_eq!(
            get_char_width32_a(DC, 0x41, 0x100, widths.as_mut_ptr() as usize),
            0
        );
        assert_eq!(
            get_char_width32_w(DC, 0x42, 0x41, widths.as_mut_ptr() as usize),
            0
        );
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    }

    /// GetOutlineTextMetricsA: the structure 212 bytes, its names after it in the ANSI code page,
    /// their offsets the narrow ones, its TEXTMETRICA as the capture's (0x1E to 0xFF).
    #[test]
    fn outline_metrics_convert() {
        reset();
        let wide_size = crate::imports::host::outline_metric().len() as u32;
        assert_eq!(get_outline_text_metrics_w(DC, 0, 0), wide_size);
        let size = 212 + 7 + 5 + 6 + 10;
        // SAFETY: the tests' own buffer, and none.
        unsafe {
            assert_eq!(
                get_outline_text_metrics_a(DC, 0, core::ptr::null_mut()),
                size
            );
            let mut buffer = [0u32; 64];
            let bytes = buffer.as_mut_ptr() as *mut u8;
            assert_eq!(get_outline_text_metrics_a(DC, size, bytes), size);
            let all = buffer.as_bytes();
            let metric = OutlineTextMetricA::from_bytes(all).unwrap();
            assert_eq!(metric.size, size);
            assert_eq!(
                (
                    metric.text_metrics.first_char,
                    metric.text_metrics.last_char
                ),
                (0x1E, 0xFF)
            );
            assert_eq!(metric.fields.em_square, 2048);
            let name = |offset: u32| {
                let rest = &all[offset as usize..];
                String::from_utf8(rest[..rest.iter().position(|&b| b == 0).unwrap()].to_vec())
                    .unwrap()
            };
            assert_eq!(name(metric.fields.family_name), "Family");
            assert_eq!(name(metric.fields.face_name), "Face");
            assert_eq!(name(metric.fields.style_name), "Style");
            assert_eq!(name(metric.fields.full_name), "Full name");
        }
    }

    /// GetGlyphOutlineA converts its character; a matrix that is not the identity goes to the stub
    /// routine; no GLYPHMETRICS is ERROR_INVALID_PARAMETER.
    #[test]
    fn glyph_outlines_check_their_arguments() {
        reset();
        let mut metrics = [0u32; 5];
        let at = metrics.as_mut_ptr() as usize;
        let identity = [0x0001_0000u32, 0, 0, 0x0001_0000];
        // SAFETY: the tests' own matrices and buffers.
        unsafe {
            assert_eq!(get_glyph_outline_a(DC, 0x80, 0, at, 0, 0, &identity), 32);
            assert_eq!(get_glyph_outline_w(DC, 0x41, 1, at, 0, 0, &identity), 32);
            assert_eq!(get_glyph_outline_a(DC, 7, 0x81, at, 0, 0, &identity), 32);
            assert_eq!(
                fonts(|fonts| fonts.glyphs.clone()),
                [(0x20AC, 0), (0x41, 1), (7, 0x81)]
            );
            assert_eq!(
                get_glyph_outline_w(DC, 0x41, 0, 0, 0, 0, &identity),
                GDI_ERROR
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            let doubled = [0x0002_0000u32, 0, 0, 0x0002_0000];
            assert_eq!(
                get_glyph_outline_w(DC, 0x41, 0, at, 0, 0, &doubled),
                GDI_ERROR
            );
            assert_eq!(
                get_glyph_outline_w(DC, 0x41, 2, at, 0, 0, &identity),
                GDI_ERROR,
                "GGO_NATIVE"
            );
            assert_eq!(last_error(), rtl::winerror::ERROR_CALL_NOT_IMPLEMENTED);
        }
    }

    /// GetFontData answers the kernel's answer, GDI_ERROR included, leaving the last error.
    #[test]
    fn font_data_answers_the_kernels() {
        reset();
        let mut buffer = [0u8; 8];
        assert_eq!(get_font_data(DC, 0x6461_6568, 0, 0, 0), 54);
        assert_eq!(
            get_font_data(DC, 0x6461_6568, 50, buffer.as_mut_ptr() as usize, 8),
            4
        );
        assert_eq!(buffer[..5], [0xAB, 0xAB, 0xAB, 0xAB, 0]);
        assert_eq!(
            get_font_data(DC, 0x6461_6568, 54, buffer.as_mut_ptr() as usize, 8),
            GDI_ERROR
        );
        assert_eq!(last_error(), 0xF2F2);
    }
}
