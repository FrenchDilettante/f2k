//! Icons and cursors from files: PrivateExtractIconsW/A and PrivateExtractIconExW/A (SHELL32's
//! ExtractIcon path: the icons of an .exe's or a .dll's resources, or of an .ico file), and
//! LoadCursorFromFileW/A (a .cur file, or an .ico one), each file read whole ([`super::files`]).
//!
//! As the icons capture shows Windows 2000's:
//!
//! - PrivateExtractIcons with no icon buffer answers how many icon groups the file holds; with one,
//!   it makes an icon of each group from the index on (each `cx` by `cy`, the image
//!   LookupIconIdFromDirectoryEx picks), its image's RT_ICON id with it when asked, and answers how
//!   many it made (0 for an index past the last); a file it cannot open is 0xFFFFFFFF with
//!   CreateFile's last error. A size's high word asks a second icon of each group at that size
//!   (PrivateExtractIconEx's large and small). A negative index names a group by its resource id.
//!   The last error is 0 after each (CreateFile's, which clears it).
//! - PrivateExtractIconEx at index -1 with no buffers answers the count; otherwise it extracts the
//!   large icons (SM_CXICON) and the small ones (SM_CXSMICON) asked for, answering how many it made
//!   of both.
//! - LoadCursorFromFile makes a new cursor of the file's at SM_CXCURSOR by SM_CYCURSOR (a .cur
//!   file's hotspot, an .ico's center), a new one at each call; a file it cannot open is NULL with
//!   CreateFile's last error.
//!
//! Seam: animated cursors (.ani, a RIFF file) are not read: NULL with ERROR_INVALID_DATA.

use rtl::edge::{InStr, InWStr, OutBuf};
use rtl::icon::image::Dib;
use rtl::icon::{lookup, CursorData, ICON_SIZE};
use rtl::winerror::ERROR_INVALID_DATA;

use super::files::Source;
use super::{display_bits, image};
use crate::imports::{self, HeapBlock};
use crate::{failed, with_wide_z};

/// The small icons' side, SM_CXSMICON.
const SMALL: i32 = 16;

/// Run `f` on the caller's wide path, copied NUL-terminated; none for no room.
///
/// # Safety
///
/// `path` is the caller's NUL-terminated UTF-16 string.
unsafe fn with_path<R>(path: *const u16, f: impl FnOnce(&[u16]) -> R) -> Option<R> {
    // SAFETY: the caller's string (the contract).
    let units = unsafe { InWStr::new(path) }.units();
    let mut copy = HeapBlock::new(2 * (units.len() + 1))?;
    let out = copy.units_mut();
    units.copy_to(&mut out[..units.len()]);
    Some(f(copy.units()))
}

/// The file at `path`, read whole: its bytes, or the last error set.
fn read(path: &[u16]) -> Option<HeapBlock> {
    imports::read_whole_file(path)
        .map_err(imports::set_last_error)
        .ok()
}

/// PrivateExtractIcons' work over the file at `path` (see the module notes).
fn extract(
    path: &[u16],
    index: i32,
    (cx, cy): (u32, u32),
    mut icons: Option<OutBuf<u32>>,
    mut ids: Option<OutBuf<u32>>,
    count: u32,
) -> u32 {
    let Some(file) = read(path) else {
        return u32::MAX;
    };
    let Some(source) = Source::parse(file.bytes()) else {
        imports::set_last_error(0);
        return 0;
    };
    let Some(out) = icons.as_mut() else {
        imports::set_last_error(0);
        return source.groups() as u32;
    };
    let mut sizes = [(cx as u16 as i32, cy as u16 as i32), (0, 0)];
    let pairs = cx >> 16 != 0;
    sizes[1] = ((cx >> 16) as i32, (cy >> 16) as i32);
    let sizes = if pairs { &sizes[..] } else { &sizes[..1] };
    let groups = if pairs { count / 2 } else { count };
    let mut made = 0usize;
    for group in 0..groups as i32 {
        let at = if index < 0 { index } else { index + group };
        let Some(directory) = source.group(at) else {
            break;
        };
        for &(width, height) in sizes {
            let Some((icon, id)) = group_icon(&source, directory.bytes(), width, height) else {
                continue;
            };
            out.set(made, icon as u32);
            if let Some(ids) = ids.as_mut() {
                ids.set(made, u32::from(id));
            }
            made += 1;
        }
        if index < 0 {
            break;
        }
    }
    imports::set_last_error(0);
    made as u32
}

/// An icon of a group's `directory` of `source` at `width` by `height`: its handle and its image's
/// id.
fn group_icon(source: &Source, directory: &[u8], width: i32, height: i32) -> Option<(usize, u16)> {
    let index = lookup(directory, true, width, height, display_bits())?;
    let entry = rtl::icon::candidates(directory, true).nth(index)?;
    let dib = Dib::parse(source.image(entry.id)?)?;
    let (width, height) = match (width, height) {
        (0, 0) => (dib.width, dib.height),
        size => size,
    };
    let made = image::of_dib(&dib, width, height, false)?;
    let data = CursorData {
        is_icon: 1,
        width,
        height,
        hotspot_x: width / 2,
        hotspot_y: height / 2,
        bits_per_pixel: dib.bpp,
        ..CursorData::default()
    };
    image::make(&data, Some(&made)).map(|icon| (icon, entry.id))
}

/// The caller's buffer of `count` handles or ids; none for null.
///
/// # Safety
///
/// A non-null `at` is the caller's buffer of `count` entries.
unsafe fn buffer<'a>(at: *mut u32, count: u32) -> Option<OutBuf<'a, u32>> {
    // SAFETY: the caller's contract.
    unsafe { OutBuf::optional(at, count as usize) }
}

/// The caller's two buffers of `count` entries each, either null.
///
/// # Safety
///
/// As [`buffer`]'s, for each.
unsafe fn buffers<'a>(
    first: *mut u32,
    second: *mut u32,
    count: u32,
) -> (Option<OutBuf<'a, u32>>, Option<OutBuf<'a, u32>>) {
    // SAFETY: the caller's contract.
    let first = unsafe { buffer(first, count) };
    // SAFETY: the caller's contract.
    let second = unsafe { buffer(second, count) };
    (first, second)
}

/// PrivateExtractIconsW: see the module notes.
///
/// # Safety
///
/// The caller's path, buffers of `count` entries or null, as for the platform's.
#[unsafe(export_name = "f2k_export_PrivateExtractIconsW")]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn private_extract_icons_w(
    path: *const u16,
    index: i32,
    cx: u32,
    cy: u32,
    icons: *mut u32,
    ids: *mut u32,
    count: u32,
    _flags: u32,
) -> u32 {
    // SAFETY: the caller's buffers (the contract).
    let (icons, ids) = unsafe { buffers(icons, ids, count) };
    // SAFETY: the caller's path (the contract).
    unsafe {
        with_path(path, |path| {
            extract(path, index, (cx, cy), icons, ids, count)
        })
    }
    .unwrap_or(u32::MAX)
}

/// PrivateExtractIconsA: PrivateExtractIconsW's, the path ANSI.
///
/// # Safety
///
/// As PrivateExtractIconsW's, the path ANSI.
#[unsafe(export_name = "f2k_export_PrivateExtractIconsA")]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn private_extract_icons_a(
    path: *const u8,
    index: i32,
    cx: u32,
    cy: u32,
    icons: *mut u32,
    ids: *mut u32,
    count: u32,
    _flags: u32,
) -> u32 {
    // SAFETY: the caller's buffers (the contract).
    let (icons, ids) = unsafe { buffers(icons, ids, count) };
    // SAFETY: the caller's path (the contract).
    let path = unsafe { InStr::new(path) };
    with_wide_z(path.bytes(), |path| {
        extract(path, index, (cx, cy), icons, ids, count)
    })
    .unwrap_or(u32::MAX)
}

/// PrivateExtractIconEx's work (see the module notes).
fn extract_ex(
    path: &[u16],
    index: i32,
    large: Option<OutBuf<u32>>,
    small: Option<OutBuf<u32>>,
    count: u32,
) -> u32 {
    if index == -1 && large.is_none() && small.is_none() {
        return extract(path, 0, (0, 0), None, None, 0);
    }
    let made = |answer: u32| if answer == u32::MAX { 0 } else { answer };
    let side = ICON_SIZE as u32;
    let mut total = 0;
    if large.is_some() {
        total += made(extract(path, index, (side, side), large, None, count));
    }
    if small.is_some() {
        let side = SMALL as u32;
        total += made(extract(path, index, (side, side), small, None, count));
    }
    total
}

/// PrivateExtractIconExW: see the module notes.
///
/// # Safety
///
/// The caller's path, buffers of `count` handles or null, as for the platform's.
#[unsafe(export_name = "f2k_export_PrivateExtractIconExW")]
pub unsafe extern "system" fn private_extract_icon_ex_w(
    path: *const u16,
    index: i32,
    large: *mut u32,
    small: *mut u32,
    count: u32,
) -> u32 {
    // SAFETY: the caller's buffers (the contract).
    let (large, small) = unsafe { buffers(large, small, count) };
    // SAFETY: the caller's path (the contract).
    unsafe { with_path(path, |path| extract_ex(path, index, large, small, count)) }.unwrap_or(0)
}

/// PrivateExtractIconExA: PrivateExtractIconExW's, the path ANSI.
///
/// # Safety
///
/// As PrivateExtractIconExW's, the path ANSI.
#[unsafe(export_name = "f2k_export_PrivateExtractIconExA")]
pub unsafe extern "system" fn private_extract_icon_ex_a(
    path: *const u8,
    index: i32,
    large: *mut u32,
    small: *mut u32,
    count: u32,
) -> u32 {
    // SAFETY: the caller's buffers (the contract).
    let (large, small) = unsafe { buffers(large, small, count) };
    // SAFETY: the caller's path (the contract).
    let path = unsafe { InStr::new(path) };
    with_wide_z(path.bytes(), |path| {
        extract_ex(path, index, large, small, count)
    })
    .unwrap_or(0)
}

/// LoadCursorFromFile's work over the file at `path` (see the module notes).
fn cursor_from_file(path: &[u16]) -> Option<usize> {
    let file = read(path)?;
    let Some(source) = Source::parse(file.bytes()) else {
        return failed(ERROR_INVALID_DATA);
    };
    let directory = source.group(0)?;
    let side = ICON_SIZE;
    let index = lookup(directory.bytes(), true, side, side, display_bits())?;
    let id = rtl::icon::candidates(directory.bytes(), true)
        .nth(index)?
        .id;
    let Some(dib) = source.image(id).and_then(Dib::parse) else {
        return failed(ERROR_INVALID_DATA);
    };
    let made = image::of_dib(&dib, side, side, false)?;
    let (x, y) = source
        .hotspot(id)
        .unwrap_or((dib.width / 2, dib.height / 2));
    let data = CursorData {
        width: side,
        height: side,
        hotspot_x: x * side / dib.width,
        hotspot_y: y * side / dib.height,
        bits_per_pixel: dib.bpp,
        ..CursorData::default()
    };
    image::make(&data, Some(&made))
}

/// LoadCursorFromFileW: a cursor of the .cur or .ico file at `path` (see the module notes).
///
/// # Safety
///
/// `path` is the caller's NUL-terminated UTF-16 string, as for the platform's.
#[unsafe(export_name = "f2k_export_LoadCursorFromFileW")]
pub unsafe extern "system" fn load_cursor_from_file_w(path: *const u16) -> usize {
    // SAFETY: the caller's path (the contract).
    unsafe { with_path(path, cursor_from_file) }
        .flatten()
        .unwrap_or(0)
}

/// LoadCursorFromFileA: LoadCursorFromFileW's, the path ANSI.
///
/// # Safety
///
/// `path` is the caller's NUL-terminated ANSI string, as for the platform's.
#[unsafe(export_name = "f2k_export_LoadCursorFromFileA")]
pub unsafe extern "system" fn load_cursor_from_file_a(path: *const u8) -> usize {
    // SAFETY: the caller's path (the contract).
    let path = unsafe { InStr::new(path) };
    with_wide_z(path.bytes(), cursor_from_file)
        .flatten()
        .unwrap_or(0)
}
