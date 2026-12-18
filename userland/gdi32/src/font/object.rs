//! GetObjectW and GetObjectA: a font object's LOGFONT over the kernel's service, a stock
//! object's description from gdi32 alone ([`crate::stock`]), a bitmap's from [`crate::bitmap`].

use super::*;

/// GetObject of a process's object of a kind GetObject does not describe yet (a pen's LOGPEN):
/// logged for `entry`, once per process for the kind; the call fails as the
/// service answers.
fn log_undescribed(entry: &rtl::stub::Entry, object: usize, size: i32, buffer: usize) {
    static LOGGED: rtl::stub::Logged<4> = rtl::stub::Logged::new();
    let what = match object_of(object as u32) {
        Some((OBJ_PEN, _)) => "a pen's LOGPEN",
        _ => return,
    };
    let args = [object as u64, size as u32 as u64, buffer as u64];
    // SAFETY: the arguments as GetObject's kinds read them (no string).
    unsafe {
        stub::unhandled_once(
            &LOGGED,
            object_of(object as u32).map_or(0, |(kind, _)| kind),
            entry,
            format_args!("{what} is not yet described: only fonts are"),
            &args,
        )
    };
}

/// GetObjectW: a stock object's description ([`crate::stock::get_object`]'s, a negative count no
/// limit there); a font object's LOGFONTW over the service, its first `size` bytes into `buffer`,
/// their number (the whole size for no buffer); a brush's LOGBRUSH as the service answers it
/// (whole for any count but none, its first `size` bytes copied, as [`crate::stock`] answers a
/// stock brush); 0 with the last error for a handle that names no object or a negative size. A
/// bitmap's is [`crate::bitmap::get_object`]'s.
#[unsafe(export_name = "f2k_export_GetObjectW")]
pub extern "system" fn get_object_w(object: usize, size: i32, buffer: usize) -> i32 {
    if object_kind(object as u32) == Some(rtl::dib::OBJ_BITMAP) {
        return crate::bitmap::get_object(object, size, buffer);
    }
    if let Some((index, _)) = stock_object(object as u32) {
        return crate::stock::get_object(index, size, buffer, false);
    }
    if size < 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let answer = answered(imports::object(object, size as u32, Caller(buffer)));
    if answer.is_none() {
        log_undescribed(&crate::spec::GetObjectW, object, size, buffer);
    }
    answer.map_or(0, |size| size as i32)
}

/// GetObjectA: a stock object's description ([`crate::stock::get_object`]'s, a stock font's face
/// name converted, a negative count no limit there as in the wide form); a font object's LOGFONTA
/// (GetObjectW's, its face name converted), its first `size` bytes into `buffer`, their number
/// (the whole size for no buffer); a brush's, a pen's and a bitmap's as GetObjectW answers them
/// (they hold no string); 0 with the last error for a handle that names no object or a negative
/// size.
///
/// # Safety
///
/// The caller's buffer of `size` bytes (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_GetObjectA")]
pub unsafe extern "system" fn get_object_a(object: usize, size: i32, buffer: *mut u8) -> i32 {
    if object_kind(object as u32) == Some(rtl::dib::OBJ_BITMAP) {
        return crate::bitmap::get_object(object, size, buffer as usize);
    }
    if matches!(
        object_of(object as u32),
        Some((OBJ_BRUSH | OBJ_PEN | OBJ_EXTPEN, _))
    ) {
        // A brush's LOGBRUSH and a pen's LOGPEN or EXTLOGPEN have no string: the wide form's.
        return get_object_w(object, size, buffer as usize);
    }
    if let Some((index, _)) = stock_object(object as u32) {
        return crate::stock::get_object(index, size, buffer as usize, true);
    }
    if size < 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let mut wide = LogFontW::zeroed();
    if answered(imports::object(
        object,
        size_of::<LogFontW>() as u32,
        Caller::of_mut(&mut wide),
    ))
    .is_none()
    {
        log_undescribed(&crate::spec::GetObjectA, object, size, buffer as usize);
        return 0;
    }
    let narrow = narrow_log_font(&wide, imports::unicode_to_multi_byte);
    let bytes = narrow.as_bytes();
    if buffer.is_null() {
        return bytes.len() as i32;
    }
    let length = bytes.len().min(size as usize);
    // SAFETY: the caller's buffer of `size` bytes.
    let mut out = unsafe { OutBuf::new(buffer, length) };
    out.put(&bytes[..length]);
    length as i32
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide_z;

    use super::*;
    use crate::font::create_font_indirect_w;
    use crate::font::tests::{last_error, reset};
    use crate::imports::host::FIRST_FONT;

    /// A created font's GetObjectW over the service: its first `size` bytes copied, their number
    /// (the whole 92 for no buffer, 0 for a count of none, nothing written either way); a
    /// negative size is refused with ERROR_INVALID_PARAMETER before the service is asked.
    ///
    /// Pins: gdi32.GetObjectW
    #[test]
    fn a_created_fonts_buffer_rules() {
        reset();
        let mut log_font = LogFontW::zeroed();
        log_font.height = -11;
        log_font.weight = FW_NORMAL;
        log_font.face_name[..10].copy_from_slice(&wide_z("F2K Tahoma")[..10]);
        let font = create_font_indirect_w(&log_font);
        assert_eq!(font, FIRST_FONT);
        let mut buffer = [0xCCu8; 96];
        assert_eq!(get_object_w(font, 6, buffer.as_mut_ptr() as usize), 6);
        assert_eq!(&buffer[..4], &(-11i32).to_le_bytes());
        assert_eq!(buffer[6], 0xCC, "past the count untouched");
        buffer.fill(0xCC);
        assert_eq!(get_object_w(font, 0, buffer.as_mut_ptr() as usize), 0);
        assert_eq!(buffer[0], 0xCC, "a count of none writes nothing");
        assert_eq!(
            get_object_w(font, 0, 0),
            92,
            "no buffer answers the whole size"
        );
        assert_eq!(get_object_w(font, 92, buffer.as_mut_ptr() as usize), 92);
        assert_eq!(&buffer[..92], log_font.as_bytes());
        assert_eq!(get_object_w(font, -1, buffer.as_mut_ptr() as usize), 0);
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    }
}
