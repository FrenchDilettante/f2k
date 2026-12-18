//! CreateFont and CreateFontIndirect: a font object of the LOGFONT their arguments make, its
//! handle over the kernel's service (see [`super`]'s notes).

use super::*;

// --- Font objects --------------------------------------------------------------------------------

/// A font object of `log_font`: its handle, or NULL with the last error.
fn create(log_font: &LogFontW) -> usize {
    answered(imports::create_font(Caller::of(log_font))).map_or(0, |font| font as usize)
}

/// CreateFontIndirectW: a font object of the caller's LOGFONTW, as it is (GetObject answers it
/// back); NULL with ERROR_INVALID_PARAMETER for none.
#[unsafe(export_name = "f2k_export_CreateFontIndirectW")]
pub extern "system" fn create_font_indirect_w(log_font: *const LogFontW) -> usize {
    if log_font.is_null() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    answered(imports::create_font(Caller(log_font as usize))).map_or(0, |font| font as usize)
}

/// CreateFontIndirectA: the LOGFONTA's face name converted, then CreateFontIndirectW's font.
///
/// # Safety
///
/// The caller's LOGFONTA (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_CreateFontIndirectA")]
pub unsafe extern "system" fn create_font_indirect_a(log_font: *const LogFontA) -> usize {
    // SAFETY: the caller's structure, or null.
    let Some(log_font) = (unsafe { In::optional(log_font) }) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    create(&wide_log_font(
        &log_font.read(),
        imports::multi_byte_to_unicode,
    ))
}

/// The LOGFONTW CreateFont's arguments make, its face name `face` (cut to LF_FACESIZE - 1 units).
#[allow(clippy::too_many_arguments)]
fn log_font_of(
    height: i32,
    width: i32,
    escapement: i32,
    orientation: i32,
    weight: i32,
    italic: u32,
    underline: u32,
    strike_out: u32,
    char_set: u32,
    out_precision: u32,
    clip_precision: u32,
    quality: u32,
    pitch_and_family: u32,
    face: &[u16],
) -> LogFontW {
    let mut face_name = [0u16; LF_FACESIZE];
    let length = face.len().min(LF_FACESIZE - 1);
    face_name[..length].copy_from_slice(&face[..length]);
    LogFontW {
        height,
        width,
        escapement,
        orientation,
        weight,
        italic: italic as u8,
        underline: underline as u8,
        strike_out: strike_out as u8,
        char_set: char_set as u8,
        out_precision: out_precision as u8,
        clip_precision: clip_precision as u8,
        quality: quality as u8,
        pitch_and_family: pitch_and_family as u8,
        face_name,
    }
}

/// CreateFontW's and CreateFontA's body, `C` the form's character: a font object of the LOGFONTW
/// its arguments make, the face name read by [`face_from`].
///
/// # Safety
///
/// The caller's NUL-terminated face name (or null), as for the platform's.
#[allow(clippy::too_many_arguments)]
unsafe fn create_font_as<C: FaceChar>(
    height: i32,
    width: i32,
    escapement: i32,
    orientation: i32,
    weight: i32,
    italic: u32,
    underline: u32,
    strike_out: u32,
    char_set: u32,
    out_precision: u32,
    clip_precision: u32,
    quality: u32,
    pitch_and_family: u32,
    face: *const C,
) -> usize {
    // SAFETY: the caller's string, or null.
    let (units, length) = face_from(unsafe { C::face(face) });
    create(&log_font_of(
        height,
        width,
        escapement,
        orientation,
        weight,
        italic,
        underline,
        strike_out,
        char_set,
        out_precision,
        clip_precision,
        quality,
        pitch_and_family,
        &units[..length],
    ))
}

/// CreateFontW (see [`create_font_as`]).
///
/// # Safety
///
/// The caller's NUL-terminated face name (or null), as for the platform's.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_CreateFontW")]
pub unsafe extern "system" fn create_font_w(
    height: i32,
    width: i32,
    escapement: i32,
    orientation: i32,
    weight: i32,
    italic: u32,
    underline: u32,
    strike_out: u32,
    char_set: u32,
    out_precision: u32,
    clip_precision: u32,
    quality: u32,
    pitch_and_family: u32,
    face: *const u16,
) -> usize {
    // SAFETY: the caller's contract.
    unsafe {
        create_font_as(
            height,
            width,
            escapement,
            orientation,
            weight,
            italic,
            underline,
            strike_out,
            char_set,
            out_precision,
            clip_precision,
            quality,
            pitch_and_family,
            face,
        )
    }
}

/// CreateFontA (see [`create_font_as`]): the face name converted.
///
/// # Safety
///
/// The caller's NUL-terminated face name (or null), as for the platform's.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_CreateFontA")]
pub unsafe extern "system" fn create_font_a(
    height: i32,
    width: i32,
    escapement: i32,
    orientation: i32,
    weight: i32,
    italic: u32,
    underline: u32,
    strike_out: u32,
    char_set: u32,
    out_precision: u32,
    clip_precision: u32,
    quality: u32,
    pitch_and_family: u32,
    face: *const u8,
) -> usize {
    // SAFETY: the caller's contract.
    unsafe {
        create_font_as(
            height,
            width,
            escapement,
            orientation,
            weight,
            italic,
            underline,
            strike_out,
            char_set,
            out_precision,
            clip_precision,
            quality,
            pitch_and_family,
            face,
        )
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide_z;

    use super::*;
    use crate::font::tests::{last_error, reset};
    use crate::font::{get_object_a, get_object_w};
    use crate::imports::host::FIRST_FONT;

    /// The font objects: CreateFontIndirectW's LOGFONTW as given; CreateFontIndirectA's,
    /// CreateFontA's and CreateFontW's the same; GetObjectW's and GetObjectA's sizes (92 and 60)
    /// and LOGFONTA.
    #[test]
    fn font_objects_keep_their_logfont() {
        reset();
        let mut lf = LogFontW::zeroed();
        lf.height = -11;
        lf.weight = 400;
        lf.char_set = DEFAULT_CHARSET;
        lf.face_name[..10].copy_from_slice(&wide_z("F2K Tahoma")[..10]);
        let first = create_font_indirect_w(&lf);
        assert_eq!(first, FIRST_FONT);
        let mut lfa = LogFontA::zeroed();
        lfa.height = -11;
        lfa.weight = 400;
        lfa.char_set = DEFAULT_CHARSET;
        lfa.face_name[..10].copy_from_slice(b"F2K Tahoma");
        // SAFETY: the tests' own structures and names.
        let made = unsafe {
            [
                create_font_indirect_a(&lfa),
                create_font_a(
                    -11,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    0,
                    0,
                    c"F2K Tahoma".as_ptr().cast(),
                ),
                create_font_w(
                    -11,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    0,
                    0,
                    wide_z("F2K Tahoma").as_ptr(),
                ),
            ]
        };
        for font in made {
            let mut got = LogFontW::zeroed();
            assert_eq!(
                get_object_w(font, 92, &mut got as *mut LogFontW as usize),
                92
            );
            assert_eq!(got, lf);
        }
        assert_eq!(get_object_w(first, 0, 0), 92);
        // SAFETY: the tests' own buffer, and none.
        unsafe {
            assert_eq!(get_object_a(first, 0, core::ptr::null_mut()), 60);
            let mut narrow = LogFontA::zeroed();
            assert_eq!(
                get_object_a(first, 60, &mut narrow as *mut LogFontA as *mut u8),
                60
            );
            assert_eq!(narrow, lfa);
        }
        assert_eq!(create_font_indirect_w(core::ptr::null()), 0);
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    }

    /// CreateFontW and CreateFontA make the same LOGFONT of the same face name: the A form's bytes
    /// converted through the ANSI code page (0x80 the euro sign), both cut to LF_FACESIZE - 1
    /// characters; no name is the empty one.
    #[test]
    fn both_create_font_forms_read_the_face_alike() {
        reset();
        let create = |face_w: *const u16, face_a: *const u8| {
            // SAFETY: the tests' own names, or null.
            let fonts = unsafe {
                [
                    create_font_w(-11, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, face_w),
                    create_font_a(-11, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, face_a),
                ]
            };
            fonts.map(|font| {
                let mut got = LogFontW::zeroed();
                assert_eq!(
                    get_object_w(font, 92, &mut got as *mut LogFontW as usize),
                    92
                );
                got.face_name
            })
        };
        let [wide, narrow] = create(wide_z("F\u{20AC}").as_ptr(), c"F\x80".as_ptr().cast());
        assert_eq!(wide, narrow);
        assert_eq!(&wide[..3], &[0x46, 0x20AC, 0]);
        let long = "F".repeat(40);
        let long_a = std::format!("{long}\0");
        let [wide, narrow] = create(wide_z(&long).as_ptr(), long_a.as_ptr());
        assert_eq!(wide, narrow);
        assert_eq!(wide[LF_FACESIZE - 2..], [0x46, 0]);
        let [wide, narrow] = create(core::ptr::null(), core::ptr::null());
        assert_eq!((wide, narrow), ([0; LF_FACESIZE], [0; LF_FACESIZE]));
    }
}
