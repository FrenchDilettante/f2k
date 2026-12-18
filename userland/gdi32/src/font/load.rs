//! AddFontResource and RemoveFontResource: the font file a program names loaded or removed
//! through the kernel, the name looked for in the Fonts directory first (see [`super`]'s notes).

use super::*;

/// MAX_PATH: the longest font file name, its terminator included.
const MAX_PATH: usize = 260;

/// The Fonts directory, under the system root.
const FONTS: &str = "\\Fonts";

/// AddFontResourceEx's flag the kernel takes: FR_PRIVATE.
const FR_PRIVATE: u32 = 0x10;

// --- Loading -------------------------------------------------------------------------------------

/// The file `name` (no terminator, shorter than MAX_PATH) found and opened for reading, as a font
/// load looks for it (see the module notes); none, with SearchPathW's last error when it cannot be
/// found, or the open's when it cannot be opened.
fn open_font_file(name: &[u16]) -> Option<OpenFile> {
    let mut terminated = [0u16; MAX_PATH];
    terminated[..name.len()].copy_from_slice(name);
    let terminated = &terminated[..=name.len()];
    let mut found = [0u16; MAX_PATH];
    let mut length = 0;
    let separator = |unit: &u16| b"\\/:".iter().any(|&byte| *unit == u16::from(byte));
    if !name.iter().any(separator) {
        let mut fonts = [0u16; MAX_PATH];
        let root = imports::system_windows_directory(&mut fonts);
        let end = root + FONTS.len();
        if root != 0 && end < MAX_PATH {
            for (slot, unit) in fonts[root..end].iter_mut().zip(FONTS.encode_utf16()) {
                *slot = unit;
            }
            fonts[end] = 0;
            length = imports::search_path(Some(&fonts[..=end]), terminated, &mut found);
        }
    }
    if length == 0 {
        length = imports::search_path(None, terminated, &mut found);
    }
    if length == 0 {
        return None;
    }
    answered(OpenFile::open(&found[..=length]))
}

/// The units of the caller's wide name into `units` (no terminator): none for no name or one
/// longer than MAX_PATH allows.
fn wide_name<'a>(name: Option<InWStr>, units: &'a mut [u16; MAX_PATH]) -> Option<&'a [u16]> {
    let name = name?;
    let length = name.len();
    if length >= MAX_PATH {
        return None;
    }
    name.units().copy_to(&mut units[..length]);
    Some(&units[..length])
}

/// The caller's narrow name, converted, into `units` (no terminator): none for no name or one
/// longer than MAX_PATH allows.
fn narrow_name<'a>(name: Option<InStr>, units: &'a mut [u16; MAX_PATH]) -> Option<&'a [u16]> {
    let bytes = name?.bytes_within(MAX_PATH - 1)?;
    let length = imports::multi_byte_to_unicode(&mut units[..MAX_PATH - 1], bytes);
    Some(&units[..length])
}

/// A load of the font file `name` with `flags`: the faces added, or 0 with the last error.
fn add_named(name: Option<&[u16]>, flags: u32) -> i32 {
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let Some(file) = open_font_file(name) else {
        return 0;
    };
    answered(imports::add_font_resource(&file, flags & FR_PRIVATE)).map_or(0, |faces| faces as i32)
}

/// A removal of a load of the font file `name` with `flags`: whether there was one (FALSE leaves
/// the last error as the look for the file left it).
fn remove_named(name: Option<&[u16]>, flags: u32) -> u32 {
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let Some(file) = open_font_file(name) else {
        return 0;
    };
    answered(imports::remove_font_resource(&file, flags & FR_PRIVATE)).map_or(0, u32::from)
}

/// AddFontResourceExW: the TrueType font file `name` loaded, for every process, or for this one
/// alone (FR_PRIVATE): the faces it holds; 0 with the last error for a file that cannot be found
/// or is no font, or a reserved pointer that is not null (ERROR_INVALID_PARAMETER).
///
/// # Safety
///
/// The caller's NUL-terminated name, as for the platform's.
#[unsafe(export_name = "f2k_export_AddFontResourceExW")]
pub unsafe extern "system" fn add_font_resource_ex_w(
    name: *const u16,
    flags: u32,
    reserved: usize,
) -> i32 {
    if reserved != 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let mut units = [0u16; MAX_PATH];
    // SAFETY: the caller's string, or null.
    let name = wide_name(unsafe { InWStr::optional(name) }, &mut units);
    add_named(name, flags)
}

/// AddFontResourceExA: the name converted, then AddFontResourceExW's load.
///
/// # Safety
///
/// The caller's NUL-terminated name, as for the platform's.
#[unsafe(export_name = "f2k_export_AddFontResourceExA")]
pub unsafe extern "system" fn add_font_resource_ex_a(
    name: *const u8,
    flags: u32,
    reserved: usize,
) -> i32 {
    if reserved != 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let mut units = [0u16; MAX_PATH];
    // SAFETY: the caller's string, or null.
    let name = narrow_name(unsafe { InStr::optional(name) }, &mut units);
    add_named(name, flags)
}

/// AddFontResourceW: AddFontResourceExW's public load.
///
/// # Safety
///
/// The caller's NUL-terminated name, as for the platform's.
#[unsafe(export_name = "f2k_export_AddFontResourceW")]
pub unsafe extern "system" fn add_font_resource_w(name: *const u16) -> i32 {
    // SAFETY: the caller's contract, passed on.
    unsafe { add_font_resource_ex_w(name, 0, 0) }
}

/// AddFontResourceA: AddFontResourceExA's public load.
///
/// # Safety
///
/// The caller's NUL-terminated name, as for the platform's.
#[unsafe(export_name = "f2k_export_AddFontResourceA")]
pub unsafe extern "system" fn add_font_resource_a(name: *const u8) -> i32 {
    // SAFETY: the caller's contract, passed on.
    unsafe { add_font_resource_ex_a(name, 0, 0) }
}

/// RemoveFontResourceExW: one load of the font file `name` removed, the public one or this
/// process's (FR_PRIVATE); FALSE when there is none, or with the last error for a file that cannot
/// be found.
///
/// # Safety
///
/// The caller's NUL-terminated name, as for the platform's.
#[unsafe(export_name = "f2k_export_RemoveFontResourceExW")]
pub unsafe extern "system" fn remove_font_resource_ex_w(
    name: *const u16,
    flags: u32,
    reserved: usize,
) -> u32 {
    if reserved != 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let mut units = [0u16; MAX_PATH];
    // SAFETY: the caller's string, or null.
    let name = wide_name(unsafe { InWStr::optional(name) }, &mut units);
    remove_named(name, flags)
}

/// RemoveFontResourceExA: the name converted, then RemoveFontResourceExW's removal.
///
/// # Safety
///
/// The caller's NUL-terminated name, as for the platform's.
#[unsafe(export_name = "f2k_export_RemoveFontResourceExA")]
pub unsafe extern "system" fn remove_font_resource_ex_a(
    name: *const u8,
    flags: u32,
    reserved: usize,
) -> u32 {
    if reserved != 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let mut units = [0u16; MAX_PATH];
    // SAFETY: the caller's string, or null.
    let name = narrow_name(unsafe { InStr::optional(name) }, &mut units);
    remove_named(name, flags)
}

/// RemoveFontResourceW: RemoveFontResourceExW's removal of a public load.
///
/// # Safety
///
/// The caller's NUL-terminated name, as for the platform's.
#[unsafe(export_name = "f2k_export_RemoveFontResourceW")]
pub unsafe extern "system" fn remove_font_resource_w(name: *const u16) -> u32 {
    // SAFETY: the caller's contract, passed on.
    unsafe { remove_font_resource_ex_w(name, 0, 0) }
}

/// RemoveFontResourceA: RemoveFontResourceExA's removal of a public load.
///
/// # Safety
///
/// The caller's NUL-terminated name, as for the platform's.
#[unsafe(export_name = "f2k_export_RemoveFontResourceA")]
pub unsafe extern "system" fn remove_font_resource_a(name: *const u8) -> u32 {
    // SAFETY: the caller's contract, passed on.
    unsafe { remove_font_resource_ex_a(name, 0, 0) }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide_z;

    use super::*;
    use crate::font::tests::{fonts, last_error, reset};
    use crate::imports::host::LAST_ERROR;

    /// The capture's load section: the private load twice (W and A), two removals and a third
    /// refused; the missing file 0; the public load and its removals. Each looks in the Fonts
    /// directory first and leaves its ERROR_FILE_NOT_FOUND; every open is closed.
    #[test]
    fn loads_look_in_the_fonts_directory_first() {
        reset();
        let file = wide_z("f2ktahom.ttf");
        // SAFETY: the tests' own names.
        unsafe {
            assert_eq!(add_font_resource_ex_w(file.as_ptr(), 0x10, 0), 1);
            assert_eq!(last_error(), 2);
            assert_eq!(
                add_font_resource_ex_a(c"f2ktahom.ttf".as_ptr().cast(), 0x10, 0),
                1
            );
            assert_eq!(
                remove_font_resource_ex_a(c"f2ktahom.ttf".as_ptr().cast(), 0x10, 0),
                1
            );
            assert_eq!(remove_font_resource_ex_w(file.as_ptr(), 0x10, 0), 1);
            LAST_ERROR.with(|error| error.set(0xF2F2));
            assert_eq!(remove_font_resource_ex_w(file.as_ptr(), 0x10, 0), 0);
            assert_eq!(
                last_error(),
                2,
                "the Fonts directory's look, not the removal"
            );
            assert_eq!(
                add_font_resource_ex_w(wide_z("f2knone.ttf").as_ptr(), 0x10, 0),
                0
            );
            assert_eq!(last_error(), 2);
            assert_eq!(add_font_resource_w(file.as_ptr()), 1);
            assert_eq!(fonts(|fonts| fonts.loads), [1, 0]);
            assert_eq!(remove_font_resource_w(file.as_ptr()), 1);
            assert_eq!(remove_font_resource_a(c"f2ktahom.ttf".as_ptr().cast()), 0);
            assert_eq!(add_font_resource_ex_w(file.as_ptr(), 0, 4), 0, "reserved");
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(add_font_resource_w(core::ptr::null()), 0);
            assert_eq!(
                add_font_resource_w(wide_z("C:\\x\\f2ktahom.ttf").as_ptr()),
                0
            );
        }
        let opened = fonts(|fonts| fonts.opened.clone());
        assert_eq!(opened[0], "C:\\WINNT\\Fonts|f2ktahom.ttf");
        assert_eq!(opened[1], "|f2ktahom.ttf");
        assert_eq!(
            opened.last().unwrap(),
            "|C:\\x\\f2ktahom.ttf",
            "a path is looked for as named"
        );
        assert_eq!(fonts(|fonts| fonts.open), 0, "every open closed");
    }
}
