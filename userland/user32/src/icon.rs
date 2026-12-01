//! Icons: LoadIconW and LoadIconA, CreateIcon and CreateIconIndirect, GetIconInfo, CopyIcon and
//! DestroyIcon, over win32k's cursor and icon records ([`imports`]); the resources' calls
//! ([`resource`]: LookupIconIdFromDirectory(Ex), CreateIconFromResource(Ex), LoadImage's
//! IMAGE_ICON), drawing ([`draw`]: DrawIcon, DrawIconEx), copying ([`copy`]: CopyImage) and the
//! files' ([`extract`]: PrivateExtractIcons(Ex), LoadCursorFromFile).
//!
//! An icon or cursor is a record of win32k's holding its image: Windows 2000's mask bitmap and
//! color bitmap (a monochrome one's mask twice as high), as rtl::icon::image lays them out in one
//! run of bytes ([`image`]). user32 makes the image (from a resource's DIB, from bitmaps or
//! planes) and hands it in with the record's data (NtUserSetCursorIconData); it reads it back to
//! draw it, to copy it and to make GetIconInfo's bitmaps (NtUserGetIconInfo). The stock icons
//! (IDI_*) are the system's records, holding no image: their art is F2K's own ([`art`]), drawn for
//! every record of the module 0 and an IDI_ id.
//!
//! A module's icon is its RT_GROUP_ICON resource: a directory of RT_ICON images, of which LoadIcon
//! takes the one LookupIconIdFromDirectoryEx picks for SM_CXICON by SM_CYICON on the display
//! (rtl::icon's [`lookup`]). LoadIcon's icons are shared (LR_SHARED): the kernel answers the icon
//! already loaded from the resource at that size, and only failing one is a record made and
//! filled in.
//!
//! As the icons capture shows Windows 2000's:
//!
//! - CreateIcon makes a monochrome icon of one plane of one bit (no color bitmap, the mask twice as
//!   high) and a color one otherwise, and GetIconInfo says of either fIcon FALSE; the hotspot is
//!   the center;
//! - CreateIconIndirect copies the bitmaps it is given (they stay the caller's); with no mask it
//!   answers NULL, the last error untouched; an icon's hotspot is its center, a cursor's the one
//!   given;
//! - GetIconInfo answers new bitmaps the caller deletes, the color one of the screen's format; NULL
//!   or a destroyed icon is FALSE with ERROR_INVALID_CURSOR_HANDLE;
//! - CopyIcon makes a new icon of the process's own of the source's image, not shared; DestroyIcon
//!   destroys a record of the process's own and leaves a shared one, answering TRUE; a handle
//!   naming no cursor or icon is ERROR_INVALID_CURSOR_HANDLE for both.

use rtl::display::{DevModeW, ENUM_CURRENT_SETTINGS};
use rtl::edge::{In, InBuf, Out};
use rtl::icon::image::Dib;
use rtl::icon::{lookup, CursorData, GroupEntry, IconInfo, ICON_SIZE, RT_GROUP_ICON, RT_ICON};
use rtl::pod::Pod;
// ERROR_RESOURCE_DATA_NOT_FOUND: a group icon that lists no image, or an image F2K cannot
// read. ERROR_INVALID_PARAMETER: CreateIcon's size that is none.
use rtl::winerror::{ERROR_INVALID_PARAMETER, ERROR_RESOURCE_DATA_NOT_FOUND};

use crate::imports::{self, ResourceName};
use crate::{failed, failed_with, spec};

mod art;
pub mod copy;
pub mod draw;
pub mod extract;
mod files;
pub mod image;
pub mod resource;

use image::Owned;

/// LoadImage's and CopyImage's flags (winuser.h's LR_*).
pub const LR_MONOCHROME: u32 = 0x0001;
pub const LR_COPYRETURNORG: u32 = 0x0004;
pub const LR_COPYDELETEORG: u32 = 0x0008;
pub const LR_LOADFROMFILE: u32 = 0x0010;
pub const LR_DEFAULTSIZE: u32 = 0x0040;
pub const LR_CREATEDIBSECTION: u32 = 0x2000;
pub const LR_SHARED: u32 = 0x8000;

/// The last error Windows 2000 leaves when it stretches an icon or a bitmap to another size
/// (ERROR_INVALID_HANDLE: the icons capture's CreateIconFromResource of the 16 by 16 image,
/// CreateIconFromResourceEx and CopyImage to 16 by 16).
pub const STRETCHED: u32 = 6;

/// LoadIconW: a stock icon (no module, an IDI_ id), or the module's group icon `name` at the
/// standard icon size; see [`load_icon`].
///
/// # Safety
///
/// `name` is a resource id or the address of a NUL-terminated UTF-16 string, as for the
/// platform's.
#[unsafe(export_name = "f2k_export_LoadIconW")]
pub unsafe extern "system" fn load_icon_w(instance: usize, name: *const u16) -> usize {
    // SAFETY: the caller's contract.
    unsafe {
        load_icon(
            &spec::LoadIconW,
            instance,
            ResourceName::Wide(name as usize),
        )
    }
}

/// LoadIconA: LoadIconW's, the name an ANSI string or a number.
///
/// # Safety
///
/// As LoadIconW's, the string ANSI.
#[unsafe(export_name = "f2k_export_LoadIconA")]
pub unsafe extern "system" fn load_icon_a(instance: usize, name: *const u8) -> usize {
    // SAFETY: the caller's contract.
    unsafe {
        load_icon(
            &spec::LoadIconA,
            instance,
            ResourceName::Narrow(name as usize),
        )
    }
}

/// LoadIcon's core: with no module, the stock icon the id names (the same handle from either
/// form), NULL with ERROR_RESOURCE_TYPE_NOT_FOUND for an id that names none (as LoadCursor answers
/// one); a stock icon by name goes to the stub routine. A module's icon: its group found, the
/// image picked, the shared icon answered or made.
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
unsafe fn load_icon(entry: &rtl::stub::Entry, instance: usize, name: ResourceName) -> usize {
    if instance == 0 {
        return match name.id() {
            Some(id) => crate::cursor::stock(id, RT_ICON),
            None => {
                let raw = match name {
                    ResourceName::Wide(raw) | ResourceName::Narrow(raw) => raw,
                };
                // SAFETY: the arguments as the export's kinds read them: a handle and an address,
                // neither read as memory.
                unsafe {
                    crate::stub::stubbed(
                        entry,
                        "stock icons by name: user32 has no icon resources",
                        &[instance as u64, raw as u64],
                    ) as usize
                }
            }
        };
    }
    let flags = LR_SHARED | LR_DEFAULTSIZE;
    // SAFETY: the caller's contract.
    unsafe { module_icon(instance, name, 0, 0, flags) }.unwrap_or(0)
}

/// The bits per pixel of the display's current mode (8 when it cannot be asked).
pub fn display_bits() -> u32 {
    let mut mode = DevModeW::zeroed();
    mode.size = core::mem::size_of::<DevModeW>() as u16;
    match imports::enum_display_settings(0, ENUM_CURRENT_SETTINGS, &raw mut mode as usize, 0) {
        Ok(()) if mode.bits_per_pel != 0 => mode.bits_per_pel,
        _ => 8,
    }
}

/// The module's group icon `name` at `cx` by `cy` (0: SM_CXICON with LR_DEFAULTSIZE, else the
/// image's own), as LoadIcon and LoadImage's IMAGE_ICON load it: with LR_SHARED the one loaded
/// before at that size, else a record made and filled in from the image LookupIconIdFromDirectoryEx
/// picks (LR_MONOCHROME: monochrome); none with the last error.
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
pub unsafe fn module_icon(
    module: usize,
    name: ResourceName,
    cx: i32,
    cy: i32,
    flags: u32,
) -> Option<usize> {
    // SAFETY: the caller's contract.
    let group = unsafe { imports::find_named_resource(module, RT_GROUP_ICON, name) }?;
    let directory = imports::resource_data(module, group)?;
    let default = |side: i32| match side {
        0 if flags & LR_DEFAULTSIZE != 0 => ICON_SIZE,
        side => side,
    };
    let (cx, cy) = (default(cx), default(cy));
    let mono = flags & LR_MONOCHROME != 0;
    let bits = if mono { 1 } else { display_bits() };
    let Some(index) = lookup(directory, true, cx, cy, bits) else {
        return failed(ERROR_RESOURCE_DATA_NOT_FOUND);
    };
    let entry = GroupEntry::entries(directory).nth(index)?;
    let (width, height) = match (cx, cy) {
        (0, 0) => entry.size(),
        _ => (cx, cy),
    };
    let resource = directory.as_ptr() as usize;
    let shared = flags & LR_SHARED != 0;
    if shared {
        let existing = failed_with(
            imports::find_existing_cursor_icon(module, resource, width, height, RT_ICON),
            imports::dos_error,
        )?;
        if existing != 0 {
            return Some(existing);
        }
    }
    let bits = image::resource_dib(module, entry.id)?;
    let Some(made) = Dib::parse(bits).and_then(|dib| image::of_dib(&dib, width, height, mono))
    else {
        return failed(ERROR_RESOURCE_DATA_NOT_FOUND);
    };
    let data = CursorData {
        is_icon: 1,
        width,
        height,
        hotspot_x: width / 2,
        hotspot_y: height / 2,
        bits_per_pixel: entry.bits(),
        module: if shared { module as u32 } else { 0 },
        resource: if shared { resource as u32 } else { 0 },
        shared: u32::from(shared),
    };
    image::make(&data, Some(&made))
}

/// CopyIcon: a new icon of the process's own of the source's image, kind and size, not shared (see
/// the module notes); NULL with ERROR_INVALID_CURSOR_HANDLE for a handle naming no cursor or icon.
#[unsafe(export_name = "f2k_export_CopyIcon")]
pub extern "system" fn copy_icon(icon: usize) -> usize {
    copy::copy_icon(icon, 0, 0, 0).unwrap_or(0)
}

/// DestroyIcon: the icon destroyed, a shared one left (see the module notes); FALSE with
/// ERROR_INVALID_CURSOR_HANDLE for a handle naming no cursor or icon.
#[unsafe(export_name = "f2k_export_DestroyIcon")]
pub extern "system" fn destroy_icon(icon: usize) -> i32 {
    failed_with(imports::destroy_cursor(icon), crate::window_error).is_some() as i32
}

/// CreateIcon: an icon of the process's own, `width` by `height`, of its AND plane and its XOR
/// plane of `planes` times `bpp` bits (see the module notes); NULL with ERROR_INVALID_PARAMETER for
/// a size that is none or planes F2K does not read.
///
/// # Safety
///
/// `and` and `xor` are the caller's planes, each `height` rows of whole words, as for the
/// platform's.
#[unsafe(export_name = "f2k_export_CreateIcon")]
pub unsafe extern "system" fn create_icon(
    _instance: usize,
    width: i32,
    height: i32,
    planes: u32,
    bpp: u32,
    and: *const u8,
    xor: *const u8,
) -> usize {
    let depth = (planes & 0xFF) * (bpp & 0xFF);
    // SAFETY: the caller's planes (the contract).
    let made = unsafe { planes_image(width, height, depth, and, xor) };
    let Some(made) = made else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let data = CursorData {
        width,
        height,
        hotspot_x: width / 2,
        hotspot_y: height / 2,
        bits_per_pixel: depth,
        ..CursorData::default()
    };
    image::make(&data, Some(&made)).unwrap_or(0)
}

/// The image of CreateIcon's or CreateCursor's planes, the XOR plane of `bpp` bits; none for a size
/// that is none, a null plane or planes F2K does not read.
///
/// # Safety
///
/// `and` and `xor` are the caller's planes, each `height` rows of `width` pixels, whole words.
pub unsafe fn planes_image(
    width: i32,
    height: i32,
    bpp: u32,
    and: *const u8,
    xor: *const u8,
) -> Option<Owned> {
    let max = rtl::icon::image::MAX_SIDE;
    if !(1..=max).contains(&width) || !(1..=max).contains(&height) || and.is_null() {
        return None;
    }
    if xor.is_null() || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let rows = height as usize;
    let and_bytes = rtl::dib::word_stride(width, 1) as usize * rows;
    let xor_bytes = rtl::dib::word_stride(width, bpp) as usize * rows;
    // SAFETY: the caller's AND plane, `and_bytes` long (the contract).
    let and = unsafe { InBuf::new(and, and_bytes) }.bytes();
    // SAFETY: the caller's XOR plane, as the AND plane.
    let xor = unsafe { InBuf::new(xor, xor_bytes) }.bytes();
    image::of_planes(width, height, bpp, and, xor)
}

/// CreateIconIndirect: an icon or cursor of the process's own of the ICONINFO's bitmaps (see the
/// module notes); NULL without a mask, the last error untouched.
///
/// # Safety
///
/// The caller's ICONINFO, as for the platform's.
#[unsafe(export_name = "f2k_export_CreateIconIndirect")]
pub unsafe extern "system" fn create_icon_indirect(info: *const IconInfo) -> usize {
    if info.is_null() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    // SAFETY: the caller's structure.
    let info = unsafe { In::new(info) }.read();
    if info.mask == 0 {
        return 0;
    }
    let Some(made) = image::of_bitmaps(info.mask as usize, info.color as usize) else {
        return 0;
    };
    let (width, height) = (made.image().width(), made.image().height());
    let (hotspot_x, hotspot_y) = match info.icon {
        0 => (info.hotspot_x as i32, info.hotspot_y as i32),
        _ => (width / 2, height / 2),
    };
    let data = CursorData {
        is_icon: u32::from(info.icon != 0),
        width,
        height,
        hotspot_x,
        hotspot_y,
        bits_per_pixel: if info.color == 0 { 1 } else { 32 },
        ..CursorData::default()
    };
    image::make(&data, Some(&made)).unwrap_or(0)
}

/// GetIconInfo: the icon's or cursor's kind, hotspot and two new bitmaps, its mask and its color
/// image (none for a monochrome one), into the caller's ICONINFO; FALSE with
/// ERROR_INVALID_CURSOR_HANDLE for a handle naming no cursor or icon.
///
/// # Safety
///
/// The caller's ICONINFO, as for the platform's.
#[unsafe(export_name = "f2k_export_GetIconInfo")]
pub unsafe extern "system" fn get_icon_info(icon: usize, info: *mut IconInfo) -> i32 {
    let Some((data, made)) = image::of_record(icon) else {
        return 0;
    };
    if info.is_null() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let Some((mask, color)) = image::bitmaps(&made.image()) else {
        return 0;
    };
    let answer = IconInfo {
        icon: data.is_icon,
        hotspot_x: data.hotspot_x as u32,
        hotspot_y: data.hotspot_y as u32,
        mask: mask as u32,
        color: color.unwrap_or(0) as u32,
    };
    // SAFETY: the caller's structure.
    unsafe { Out::new(info) }.set(answer);
    1
}

#[cfg(test)]
mod tests;
