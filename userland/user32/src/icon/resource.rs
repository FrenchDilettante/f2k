//! The resources' icon calls: LookupIconIdFromDirectory(Ex), CreateIconFromResource(Ex) and
//! LoadImage's IMAGE_ICON.
//!
//! As the icons capture shows Windows 2000's:
//!
//! - LookupIconIdFromDirectoryEx picks by rtl::icon's [`lookup`] (LR_MONOCHROME as a display of one
//!   bit), reading the directory's entries as an icon group's or a cursor group's by fIcon,
//!   whatever the directory is; LookupIconIdFromDirectory is the Ex call at 0 by 0 (the first
//!   entry's size, the capture's: 16 by 16 picked from both groups whatever fIcon) and
//!   LR_DEFAULTCOLOR;
//! - CreateIconFromResourceEx takes versions 0x20000 and 0x30000 only (another, or bytes that hold
//!   no image, NULL with the last error untouched); an RT_CURSOR's two words of hotspot come first
//!   (fIcon FALSE); the size is `cx` by `cy`, 0 the image's own or with LR_DEFAULTSIZE SM_CXICON; a
//!   stretch to another size leaves the last error ERROR_INVALID_HANDLE; a monochrome image makes a
//!   monochrome icon or cursor; CreateIconFromResource is the Ex call with LR_DEFAULTSIZE (the 16
//!   by 16 image comes out 32 by 32).

use rtl::icon::image::Dib;
use rtl::icon::{lookup, CursorData};
use rtl::winerror::ERROR_RESOURCE_TYPE_NOT_FOUND;

use super::{display_bits, image, LR_DEFAULTSIZE, LR_MONOCHROME, LR_SHARED, STRETCHED};
use crate::failed;
use crate::imports::{self, ResourceName};

/// The bytes of a group directory at `directory`: its header and as many entries as it counts.
///
/// # Safety
///
/// `directory` is the caller's NEWHEADER and its entries.
unsafe fn directory_bytes<'a>(directory: *const u8) -> &'a [u8] {
    // SAFETY: the caller's header (the contract).
    let header = unsafe { rtl::edge::InBuf::new(directory, 6) }.bytes();
    let count = usize::from(u16::from_le_bytes([header[4], header[5]]));
    // SAFETY: the caller's entries follow the header (the contract).
    unsafe { rtl::edge::InBuf::new(directory, 6 + 14 * count) }.bytes()
}

/// LookupIconIdFromDirectory: LookupIconIdFromDirectoryEx at 0 by 0 and LR_DEFAULTCOLOR (see the
/// module notes).
///
/// # Safety
///
/// `directory` is the caller's group directory, as for the platform's.
#[unsafe(export_name = "f2k_export_LookupIconIdFromDirectory")]
pub unsafe extern "system" fn lookup_icon_id_from_directory(
    directory: *const u8,
    icon: i32,
) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { lookup_icon_id_from_directory_ex(directory, icon, 0, 0, 0) }
}

/// LookupIconIdFromDirectoryEx: the RT_ICON or RT_CURSOR id of the entry the pick takes (see the
/// module notes); 0 for a directory of no entries or a null one.
///
/// # Safety
///
/// `directory` is the caller's group directory, as for the platform's.
#[unsafe(export_name = "f2k_export_LookupIconIdFromDirectoryEx")]
pub unsafe extern "system" fn lookup_icon_id_from_directory_ex(
    directory: *const u8,
    icon: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> i32 {
    if directory.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract.
    let data = unsafe { directory_bytes(directory) };
    let bits = if flags & LR_MONOCHROME != 0 {
        1
    } else {
        display_bits()
    };
    let Some(index) = lookup(data, icon != 0, cx, cy, bits) else {
        return 0;
    };
    rtl::icon::candidates(data, icon != 0)
        .nth(index)
        .map_or(0, |entry| i32::from(entry.id))
}

/// CreateIconFromResource: CreateIconFromResourceEx at the default size (see the module notes).
///
/// # Safety
///
/// `bits` is the caller's `size` bytes, as for the platform's.
#[unsafe(export_name = "f2k_export_CreateIconFromResource")]
pub unsafe extern "system" fn create_icon_from_resource(
    bits: *const u8,
    size: u32,
    icon: i32,
    version: u32,
) -> usize {
    let flags = LR_DEFAULTSIZE | LR_SHARED;
    // SAFETY: the caller's contract.
    unsafe { create_icon_from_resource_ex(bits, size, icon, version, 0, 0, flags) }
}

/// CreateIconFromResourceEx: an icon or cursor of the process's own of an RT_ICON's or RT_CURSOR's
/// bytes (see the module notes); NULL for a version or bytes it does not take.
///
/// # Safety
///
/// `bits` is the caller's `size` bytes, as for the platform's.
#[unsafe(export_name = "f2k_export_CreateIconFromResourceEx")]
pub unsafe extern "system" fn create_icon_from_resource_ex(
    bits: *const u8,
    size: u32,
    icon: i32,
    version: u32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> usize {
    if bits.is_null() || !matches!(version, 0x0002_0000 | 0x0003_0000) {
        return 0;
    }
    // SAFETY: the caller's bytes (the contract).
    let data = unsafe { rtl::edge::InBuf::new(bits, size as usize) }.bytes();
    from_resource(data, icon != 0, cx, cy, flags).unwrap_or(0)
}

/// The icon (`icon`) or cursor of an RT_ICON's or RT_CURSOR's `data` at `cx` by `cy`, as
/// CreateIconFromResourceEx makes it; none when the bytes hold no image.
pub fn from_resource(data: &[u8], icon: bool, cx: i32, cy: i32, flags: u32) -> Option<usize> {
    let word = |at: usize| {
        data.get(at..at + 2)
            .map(|b| i32::from(u16::from_le_bytes([b[0], b[1]])))
    };
    let (hotspot, bytes) = match icon {
        true => (None, data),
        false => (Some((word(0)?, word(2)?)), data.get(4..)?),
    };
    let dib = Dib::parse(bytes)?;
    let side = |asked: i32, own: i32| match asked {
        0 if flags & LR_DEFAULTSIZE != 0 => rtl::icon::ICON_SIZE,
        0 => own,
        asked => asked,
    };
    let (width, height) = (side(cx, dib.width), side(cy, dib.height));
    let made = image::of_dib(&dib, width, height, flags & LR_MONOCHROME != 0)?;
    if (width, height) != (dib.width, dib.height) {
        imports::set_last_error(STRETCHED);
    }
    let (hotspot_x, hotspot_y) = match hotspot {
        None => (width / 2, height / 2),
        Some((x, y)) => (x * width / dib.width, y * height / dib.height),
    };
    let data = CursorData {
        is_icon: u32::from(icon),
        width,
        height,
        hotspot_x,
        hotspot_y,
        bits_per_pixel: dib.bpp,
        ..CursorData::default()
    };
    image::make(&data, Some(&made))
}

/// LoadImage's IMAGE_ICON (not from a file): with no module the stock icon of the OIC_ id `name`
/// (the IDI_ ids' numbers); a module's group icon at `cx` by `cy` ([`super::module_icon`]),
/// shared with LR_SHARED.
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
pub unsafe fn load_image_icon(
    instance: usize,
    name: ResourceName,
    cx: i32,
    cy: i32,
    flags: u32,
) -> usize {
    if instance == 0 {
        return match name.id() {
            Some(id) => crate::cursor::stock(id, rtl::icon::RT_ICON),
            None => failed(ERROR_RESOURCE_TYPE_NOT_FOUND).unwrap_or(0),
        };
    }
    // SAFETY: the caller's contract.
    unsafe { super::module_icon(instance, name, cx, cy, flags) }.unwrap_or(0)
}
