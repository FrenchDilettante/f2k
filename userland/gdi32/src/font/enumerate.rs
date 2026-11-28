//! The font enumerations: EnumFontFamiliesEx and EnumFontFamilies, each face's records through
//! the caller's callback, converted for the narrow forms.

use super::*;

/// Run the enumeration of the faces named `face` (every face for none) in `char_set` (with
/// `flags`) through `each`, a face at a time: the last answer of `each`, which stops it at 0 (1
/// when no face is enumerated); 0 with the last error for a DC that is none.
fn enumerate(
    dc: usize,
    face: Option<&[u16; LF_FACESIZE]>,
    char_set: u8,
    flags: u32,
    mut each: impl FnMut(&FontEnumRecord) -> i32,
) -> i32 {
    let mut answer = 1;
    for index in 0.. {
        let mut record = FontEnumRecord::zeroed();
        match answered(imports::enum_font(
            dc,
            face,
            char_set,
            flags,
            index,
            &mut record,
        )) {
            None => return 0,
            Some(false) => break,
            Some(true) => {}
        }
        answer = each(&record);
        if answer == 0 {
            break;
        }
    }
    answer
}

/// A face name's units, terminated and padded: none for an empty name.
fn face_array(units: &[u16]) -> Option<[u16; LF_FACESIZE]> {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    let units = &units[..end.min(LF_FACESIZE - 1)];
    if units.is_empty() {
        return None;
    }
    let mut face = [0u16; LF_FACESIZE];
    face[..units.len()].copy_from_slice(units);
    Some(face)
}

/// The narrow form of the wide, NUL-terminated `units`, into `bytes` (terminated, zero-padded).
fn narrow_into<const N: usize>(bytes: &mut [u8; N], units: &[u16]) {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    let written = imports::unicode_to_multi_byte(&mut bytes[..N - 1], &units[..end]);
    bytes[written..].fill(0);
}

/// The narrow forms of an enumeration's record: ENUMLOGFONTEXA and NEWTEXTMETRICEXA (its
/// TEXTMETRICA as GetTextMetricsA's: a TrueType face's characters as the ANSI code page sees the
/// font, a raster font's converted).
fn narrow_record(record: &FontEnumRecord) -> (EnumLogFontExA, NewTextMetricExA) {
    let mut log_font = EnumLogFontExA::zeroed();
    log_font.log_font = narrow_log_font(&record.log_font.log_font, imports::unicode_to_multi_byte);
    narrow_into(&mut log_font.full_name, &record.log_font.full_name);
    narrow_into(&mut log_font.style, &record.log_font.style);
    narrow_into(&mut log_font.script, &record.log_font.script);
    let wide = &record.metric.metric;
    let text_metric = if record.font_type == TRUETYPE_FONTTYPE {
        narrow_truetype_metric(&wide.text_metric)
    } else {
        narrow_text_metric(&wide.text_metric, |unit| {
            let mut byte = [0u8];
            imports::unicode_to_multi_byte(&mut byte, &[unit]);
            byte[0]
        })
    };
    let metric = NewTextMetricExA {
        metric: NewTextMetricA {
            text_metric,
            flags: wide.flags,
            size_em: wide.size_em,
            cell_height: wide.cell_height,
            avg_width: wide.avg_width,
        },
        signature: record.metric.signature,
    };
    (log_font, metric)
}

/// Call the caller's `callback` with a face's two structures, its FontType and the caller's
/// `value`: its answer.
fn call_back<L: Pod, M: Pod>(
    callback: EnumProc,
    log_font: &L,
    metric: &M,
    font_type: u32,
    value: isize,
) -> i32 {
    // SAFETY: the caller's callback, of the type the platform documents for it; the structures
    // are ours, alive for the call, which reads them alone.
    unsafe {
        callback(
            core::ptr::from_ref(log_font).cast::<u8>(),
            core::ptr::from_ref(metric).cast::<u8>(),
            font_type,
            value,
        )
    }
}

/// EnumFontFamiliesExW: the faces the LOGFONTW's face name names (every face for an empty one)
/// in its character set (each one a face covers for DEFAULT_CHARSET), each passed to `callback`
/// with its ENUMLOGFONTEXW, NEWTEXTMETRICEXW and FontType: the callback's last answer (it stops
/// the enumeration at 0), 1 when no face is enumerated; 0 with ERROR_INVALID_PARAMETER for no
/// LOGFONT or callback.
///
/// # Safety
///
/// The caller's LOGFONTW (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_EnumFontFamiliesExW")]
pub unsafe extern "system" fn enum_font_families_ex_w(
    dc: usize,
    log_font: *const LogFontW,
    callback: Option<EnumProc>,
    value: isize,
    _flags: u32,
) -> i32 {
    // SAFETY: the caller's structure, or null.
    let (Some(log_font), Some(callback)) = (unsafe { In::optional(log_font) }, callback) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let log_font = log_font.read();
    let face = face_array(&log_font.face_name);
    enumerate(dc, face.as_ref(), log_font.char_set, 0, |record| {
        call_back(
            callback,
            &record.log_font,
            &record.metric,
            record.font_type,
            value,
        )
    })
}

/// EnumFontFamiliesExA: the LOGFONTA's face name converted, then EnumFontFamiliesExW's
/// enumeration, each face's structures converted for `callback`.
///
/// # Safety
///
/// The caller's LOGFONTA (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_EnumFontFamiliesExA")]
pub unsafe extern "system" fn enum_font_families_ex_a(
    dc: usize,
    log_font: *const LogFontA,
    callback: Option<EnumProc>,
    value: isize,
    _flags: u32,
) -> i32 {
    // SAFETY: the caller's structure, or null.
    let (Some(log_font), Some(callback)) = (unsafe { In::optional(log_font) }, callback) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let wide = wide_log_font(&log_font.read(), imports::multi_byte_to_unicode);
    let face = face_array(&wide.face_name);
    enumerate(dc, face.as_ref(), wide.char_set, 0, |record| {
        let (log_font, metric) = narrow_record(record);
        call_back(callback, &log_font, &metric, record.font_type, value)
    })
}

/// EnumFontFamiliesW: the faces named `family` (every face for none), each once, in its first
/// character set, passed to `callback` with its ENUMLOGFONTW and NEWTEXTMETRICW (the first members
/// of EnumFontFamiliesExW's structures); as EnumFontFamiliesExW answers.
///
/// # Safety
///
/// The caller's NUL-terminated family name (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_EnumFontFamiliesW")]
pub unsafe extern "system" fn enum_font_families_w(
    dc: usize,
    family: *const u16,
    callback: Option<EnumProc>,
    value: isize,
) -> i32 {
    let Some(callback) = callback else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    // SAFETY: the caller's string, or null.
    let (units, length) = face_from(unsafe { u16::face(family) });
    let face = face_array(&units[..length]);
    enumerate(
        dc,
        face.as_ref(),
        DEFAULT_CHARSET,
        ENUM_FAMILIES,
        |record| {
            call_back(
                callback,
                &record.log_font,
                &record.metric,
                record.font_type,
                value,
            )
        },
    )
}

/// EnumFontFamiliesA: the family name converted, then EnumFontFamiliesW's enumeration, each
/// face's structures converted for `callback`.
///
/// # Safety
///
/// The caller's NUL-terminated family name (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_EnumFontFamiliesA")]
pub unsafe extern "system" fn enum_font_families_a(
    dc: usize,
    family: *const u8,
    callback: Option<EnumProc>,
    value: isize,
) -> i32 {
    let Some(callback) = callback else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    // SAFETY: the caller's string, or null.
    let (units, length) = face_from(unsafe { u8::face(family) });
    let face = face_array(&units[..length]);
    enumerate(
        dc,
        face.as_ref(),
        DEFAULT_CHARSET,
        ENUM_FAMILIES,
        |record| {
            let (log_font, metric) = narrow_record(record);
            call_back(callback, &log_font, &metric, record.font_type, value)
        },
    )
}

#[cfg(test)]
mod tests {
    use std::string::String;
    use std::vec::Vec;

    use rtl::testing::wide_z;

    use super::*;
    use crate::font::tests::{fonts, reset};
    use crate::imports::host::DC;

    std::thread_local! {
        static SEEN: core::cell::RefCell<Vec<(String, String, u8, u8)>> = const { core::cell::RefCell::new(Vec::new()) };
    }

    fn wide_text(units: &[u16]) -> String {
        let end = units
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(units.len());
        String::from_utf16(&units[..end]).unwrap()
    }

    fn narrow_text(bytes: &[u8]) -> String {
        let end = bytes
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(bytes.len());
        String::from_utf8(bytes[..end].to_vec()).unwrap()
    }

    unsafe extern "system" fn seen_w(
        log_font: *const u8,
        metric: *const u8,
        font_type: u32,
        value: isize,
    ) -> i32 {
        // SAFETY: the enumeration's structures.
        let (log_font, metric) = unsafe {
            (
                (log_font as *const EnumLogFontExW).read_unaligned(),
                (metric as *const NewTextMetricExW).read_unaligned(),
            )
        };
        assert_eq!(font_type, TRUETYPE_FONTTYPE);
        SEEN.with(|seen| {
            seen.borrow_mut().push((
                wide_text(&log_font.log_font.face_name),
                wide_text(&log_font.script),
                log_font.log_font.char_set,
                metric.metric.text_metric.char_set,
            ))
        });
        value as i32
    }

    unsafe extern "system" fn seen_a(
        log_font: *const u8,
        metric: *const u8,
        _font_type: u32,
        value: isize,
    ) -> i32 {
        // SAFETY: the enumeration's structures.
        let (log_font, metric) = unsafe {
            (
                (log_font as *const EnumLogFontExA).read_unaligned(),
                (metric as *const NewTextMetricExA).read_unaligned(),
            )
        };
        assert_eq!(
            (
                metric.metric.text_metric.first_char,
                metric.metric.text_metric.last_char
            ),
            (0x1E, 0xFF)
        );
        SEEN.with(|seen| {
            seen.borrow_mut().push((
                narrow_text(&log_font.log_font.face_name),
                narrow_text(&log_font.script),
                log_font.log_font.char_set,
                metric.metric.text_metric.char_set,
            ))
        });
        value as i32
    }

    fn seen() -> Vec<(String, String, u8, u8)> {
        SEEN.with(|seen| seen.take())
    }

    /// The enumerations: each face's records through the callback, converted for the narrow forms;
    /// the callback's answer the call's, its 0 stopping it; 1 when nothing is enumerated; the face
    /// name and the character set as the LOGFONT gives them, and EnumFontFamilies' each face once.
    #[test]
    fn enumerations_call_back() {
        reset();
        seen();
        let mut lf = LogFontW::zeroed();
        lf.char_set = DEFAULT_CHARSET;
        lf.face_name[..10].copy_from_slice(&wide_z("F2K Tahoma")[..10]);
        // SAFETY: the tests' own structures and callbacks.
        unsafe {
            assert_eq!(enum_font_families_ex_w(DC, &lf, Some(seen_w), 5, 0), 5);
            assert_eq!(
                seen(),
                [
                    ("F2K Tahoma".into(), "Western".into(), 0, 0),
                    ("F2K Tahoma".into(), "Cyrillic".into(), 204, 204)
                ]
            );
            assert_eq!(enum_font_families_ex_w(DC, &lf, Some(seen_w), 0, 0), 0);
            assert_eq!(seen().len(), 1, "stopped at the first");
            let mut lfa = LogFontA::zeroed();
            lfa.char_set = ANSI_CHARSET;
            lfa.face_name[..10].copy_from_slice(b"F2K Tahoma");
            assert_eq!(enum_font_families_ex_a(DC, &lfa, Some(seen_a), 1, 0), 1);
            assert_eq!(
                seen()[1],
                ("F2K Tahoma".into(), "Cyrillic".into(), 204, 204)
            );
            assert_eq!(
                enum_font_families_w(DC, wide_z("F2K Tahoma").as_ptr(), Some(seen_w), 1),
                1
            );
            assert_eq!(seen().len(), 1);
            assert_eq!(
                enum_font_families_a(DC, c"F2K No Such Face".as_ptr().cast(), Some(seen_a), 3),
                1
            );
            assert!(seen().is_empty());
            assert_eq!(enum_font_families_w(DC, core::ptr::null(), None, 1), 0);
        }
        assert_eq!(
            fonts(|fonts| fonts.enumerated.clone()),
            [
                ("F2K Tahoma".into(), DEFAULT_CHARSET, 0),
                ("F2K Tahoma".into(), DEFAULT_CHARSET, 0),
                ("F2K Tahoma".into(), ANSI_CHARSET, 0),
                ("F2K Tahoma".into(), DEFAULT_CHARSET, 1),
                ("F2K No Such Face".into(), DEFAULT_CHARSET, 1),
            ]
        );
    }
}
