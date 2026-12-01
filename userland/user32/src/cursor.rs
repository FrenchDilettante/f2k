//! The cursors: the stock cursors and a module's (LoadCursor, LoadImage's IMAGE_CURSOR), a
//! program's own (CreateCursor, DestroyCursor), the cursor's information (GetCursorInfo) and its
//! clip (ClipCursor, GetClipCursor), over win32k's cursor records and services ([`imports`]).
//!
//! The stock cursors are the system's records in win32k (made at its boot, as Windows 2000 loads
//! them from user32's resources): LoadCursor with no module finds the one of its IDC_ id there
//! (NtUserFindExistingCursorIcon on the module 0), and a class names it to the kernel as any other
//! cursor.
//!
//! A module's cursor is its RT_GROUP_CURSOR resource: a directory of RT_CURSOR images, of which
//! LoadCursor takes the one closest to SM_CXCURSOR by SM_CYCURSOR (rtl::icon's [`best_cursor`]).
//! LoadCursor's cursors are shared (LR_SHARED), as its icons are ([`crate::icon`]): the kernel
//! answers the cursor already loaded from the resource, and only failing one is a record made and
//! filled in, its image and hotspot with it (the RT_CURSOR's DIB, [`crate::icon::image`]),
//! which win32k's pointer draws. LoadImage(IMAGE_CURSOR) loads the same way, shared with
//! LR_SHARED and a new cursor of the process's own without; with no module and LR_SHARED, the
//! stock cursor of its OCR_ id (the IDC_ ids' numbers).
//!
//! CreateCursor makes a cursor of the process's own from its two planes, monochrome (the icons
//! capture: no color bitmap, the mask twice as high), not shared; DestroyCursor
//! destroys one (a shared one stays, as DestroyIcon's), the handle then naming nothing (SetCursor
//! of it fails with ERROR_INVALID_CURSOR_HANDLE, as the cursor capture shows).

use rtl::gdi::Rect;
use rtl::icon::image::Dib;
use rtl::icon::{best_cursor, CursorData, ICON_SIZE, RT_CURSOR, RT_GROUP_CURSOR};
use rtl::user::CursorInfo;
// ERROR_RESOURCE_TYPE_NOT_FOUND: LoadCursor's answer for a stock cursor id there is none of.
// ERROR_RESOURCE_DATA_NOT_FOUND: a group cursor that lists no image, or an image F2K cannot
// read. ERROR_INVALID_PARAMETER: GetCursorInfo's structure of the wrong size.
use rtl::winerror::{
    ERROR_INVALID_PARAMETER,
    ERROR_RESOURCE_DATA_NOT_FOUND,
    ERROR_RESOURCE_TYPE_NOT_FOUND,
};

use crate::imports::{self, ResourceName};
use crate::{failed, failed_with, spec, NameA, Out};

/// LoadImage's flag for a shared image (winuser.h's LR_SHARED).
const LR_SHARED: u32 = 0x8000;

/// The system's stock cursor or icon (`kind` RT_CURSOR or RT_ICON) of the IDC_ or IDI_ id `id`:
/// its handle, NULL with ERROR_RESOURCE_TYPE_NOT_FOUND for an id that names none.
pub fn stock(id: u16, kind: u16) -> usize {
    match imports::find_existing_cursor_icon(0, usize::from(id), ICON_SIZE, ICON_SIZE, kind) {
        Ok(0) => failed(ERROR_RESOURCE_TYPE_NOT_FOUND),
        Ok(handle) => Some(handle),
        Err(status) => failed(imports::dos_error(status)),
    }
    .unwrap_or(0)
}

/// LoadCursorA: a stock cursor (no module, an IDC_ id) or a module's; see [`load_cursor`].
///
/// # Safety
///
/// `name` is a resource id or a NUL-terminated string, as for the platform's.
#[unsafe(export_name = "f2k_export_LoadCursorA")]
pub unsafe extern "system" fn load_cursor_a(instance: usize, name: *const u8) -> usize {
    // SAFETY: the caller's contract.
    let id = match unsafe { NameA::new(name) } {
        NameA::Id(id) => Some(id),
        NameA::Text(_) => None,
    };
    let raw = name as usize;
    // SAFETY: the caller's contract.
    unsafe { load_cursor(&spec::LoadCursorA, instance, ResourceName::Narrow(raw), id) }
}

/// LoadCursorW: a stock cursor (no module, an IDC_ id) or a module's; see [`load_cursor`].
///
/// # Safety
///
/// `name` is a resource id or a NUL-terminated UTF-16 string, as for the platform's.
#[unsafe(export_name = "f2k_export_LoadCursorW")]
pub unsafe extern "system" fn load_cursor_w(instance: usize, name: *const u16) -> usize {
    let raw = name as usize;
    let id = (raw >> 16 == 0).then_some(raw as u16);
    // SAFETY: the caller's contract.
    unsafe { load_cursor(&spec::LoadCursorW, instance, ResourceName::Wide(raw), id) }
}

/// LoadCursor's core: with no module, the stock cursor the id names (the same handle from either
/// form), NULL with ERROR_RESOURCE_TYPE_NOT_FOUND for an id that names none (as the guiwin capture
/// shows), and a stock cursor by name to the stub routine; a module's cursor, shared
/// ([`module_cursor`]).
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
unsafe fn load_cursor(
    entry: &rtl::stub::Entry,
    instance: usize,
    name: ResourceName,
    id: Option<u16>,
) -> usize {
    match (instance, id) {
        (0, Some(id)) => stock(id, RT_CURSOR),
        (0, None) => {
            let (ResourceName::Wide(raw) | ResourceName::Narrow(raw)) = name;
            let reason = "stock cursors by name: user32 has no cursor resources";
            // SAFETY: the arguments as the export's kinds read them: a handle and an address,
            // neither read as memory.
            unsafe { crate::stub::stubbed(entry, reason, &[0, raw as u64]) as usize }
        }
        // SAFETY: the caller's contract.
        _ => unsafe { module_cursor(instance, name, true) }.unwrap_or(0),
    }
}

/// LoadImage's IMAGE_CURSOR (not from a file): with no module and LR_SHARED, the stock cursor of
/// the OCR_ id `name`; a module's cursor, shared with LR_SHARED, the process's own without.
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
pub unsafe fn load_image_cursor(instance: usize, name: ResourceName, flags: u32) -> usize {
    if instance == 0 {
        return match name.id() {
            Some(id) => stock(id, RT_CURSOR),
            None => failed(ERROR_RESOURCE_TYPE_NOT_FOUND).unwrap_or(0),
        };
    }
    // SAFETY: the caller's contract.
    unsafe { module_cursor(instance, name, flags & LR_SHARED != 0) }.unwrap_or(0)
}

/// The module's group cursor `name`: when `shared`, the one loaded before, else a record made and
/// filled in from the picked image (its size SM_CXCURSOR by SM_CYCURSOR, its hotspot and bits);
/// none with the last error (FindResourceEx's for a cursor the module lacks).
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
unsafe fn module_cursor(module: usize, name: ResourceName, shared: bool) -> Option<usize> {
    // SAFETY: the caller's contract.
    let group = unsafe { imports::find_named_resource(module, RT_GROUP_CURSOR, name) }?;
    let directory = imports::resource_data(module, group)?;
    let resource = directory.as_ptr() as usize;
    if shared {
        let existing = failed_with(
            imports::find_existing_cursor_icon(module, resource, ICON_SIZE, ICON_SIZE, RT_CURSOR),
            imports::dos_error,
        )?;
        if existing != 0 {
            return Some(existing);
        }
    }
    let Some(image) = best_cursor(directory) else {
        return failed(ERROR_RESOURCE_DATA_NOT_FOUND);
    };
    let found = imports::find_resource(module, RT_CURSOR, image, 0)?;
    let data = imports::resource_data(module, found)?;
    let word = |at: usize| {
        data.get(at..at + 2)
            .map(|b| i32::from(u16::from_le_bytes([b[0], b[1]])))
    };
    let parsed = data.get(4..).and_then(Dib::parse);
    let (Some(hotspot_x), Some(hotspot_y), Some(dib)) = (word(0), word(2), parsed) else {
        return failed(ERROR_RESOURCE_DATA_NOT_FOUND);
    };
    let side = ICON_SIZE;
    let made = crate::icon::image::of_dib(&dib, side, side, false)?;
    let data = CursorData {
        width: side,
        height: side,
        hotspot_x: hotspot_x * side / dib.width,
        hotspot_y: hotspot_y * side / dib.height,
        bits_per_pixel: dib.bpp,
        module: if shared { module as u32 } else { 0 },
        resource: if shared { resource as u32 } else { 0 },
        shared: u32::from(shared),
        ..CursorData::default()
    };
    crate::icon::image::make(&data, Some(&made))
}

/// CreateCursor: a cursor of the process's own, `width` by `height` with its hotspot at (`x`,
/// `y`), from its AND plane and XOR plane (each a monochrome bitmap, rows of whole words); see the
/// module notes. NULL with ERROR_INVALID_PARAMETER for a size not above zero.
///
/// # Safety
///
/// `and` and `xor` are the caller's planes, each `height` rows of `width` bits rounded up to whole
/// words, as for the platform's.
#[unsafe(export_name = "f2k_export_CreateCursor")]
pub unsafe extern "system" fn create_cursor(
    _instance: usize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    and: *const u8,
    xor: *const u8,
) -> usize {
    // SAFETY: the caller's planes (the contract).
    let made = unsafe { crate::icon::planes_image(width, height, 1, and, xor) };
    let Some(made) = made else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let data = CursorData {
        width,
        height,
        hotspot_x: x,
        hotspot_y: y,
        bits_per_pixel: 1,
        ..CursorData::default()
    };
    crate::icon::image::make(&data, Some(&made)).unwrap_or(0)
}

/// DestroyCursor: the cursor destroyed, a shared one left; FALSE with
/// ERROR_INVALID_CURSOR_HANDLE for a handle naming no cursor or icon.
#[unsafe(export_name = "f2k_export_DestroyCursor")]
pub extern "system" fn destroy_cursor(cursor: usize) -> i32 {
    failed_with(imports::destroy_cursor(cursor), crate::window_error).is_some() as i32
}

/// GetCursorFrameInfo: the frame `step` of the cursor `cursor` (an animated cursor's frames; F2K
/// has none): the cursor itself, its rate 0 jiffies and its steps 1 (the icons capture's, for a
/// file's cursor and IDC_ARROW); NULL with ERROR_INVALID_CURSOR_HANDLE for a handle naming no
/// cursor or icon.
///
/// # Safety
///
/// `rate` and `steps` are the caller's DWORDs, as for the platform's.
#[unsafe(export_name = "f2k_export_GetCursorFrameInfo")]
pub unsafe extern "system" fn get_cursor_frame_info(
    cursor: usize,
    _reserved: u32,
    _step: u32,
    rate: *mut u32,
    steps: *mut u32,
) -> usize {
    if failed_with(imports::get_icon_info(cursor), crate::window_error).is_none() {
        return 0;
    }
    // SAFETY: the caller's DWORDs, when given.
    if let Some(mut rate) = unsafe { Out::optional(rate) } {
        rate.set(0);
    }
    // SAFETY: as above.
    if let Some(mut steps) = unsafe { Out::optional(steps) } {
        steps.set(1);
    }
    cursor
}

/// SetSystemCursor: the system's cursor of the OCR_ id `id` (an IDC_ id's number) given the
/// image of `cursor`, which is destroyed, as Windows 2000's (it takes the cursor over). NULL is
/// FALSE with ERROR_RESOURCE_TYPE_NOT_FOUND (the icons capture: Windows 2000 looks a NULL up as a
/// resource and finds none); a handle naming no cursor of the process's own
/// ERROR_INVALID_CURSOR_HANDLE, an id naming no system cursor ERROR_INVALID_PARAMETER.
#[unsafe(export_name = "f2k_export_SetSystemCursor")]
pub extern "system" fn set_system_cursor(cursor: usize, id: u32) -> i32 {
    if cursor == 0 {
        return failed(ERROR_RESOURCE_TYPE_NOT_FOUND).unwrap_or(0);
    }
    failed_with(imports::set_system_cursor(cursor, id), imports::dos_error).is_some() as i32
}

/// GetCursorInfo: the cursor's flags (CURSOR_SHOWING while the queue it is over shows it), the
/// cursor shown and its place, into the caller's CURSORINFO; FALSE with ERROR_INVALID_PARAMETER
/// unless its cbSize is CURSORINFO's 20 (the cursor capture's 0 and 40).
///
/// # Safety
///
/// The caller's CURSORINFO, as for the platform's.
#[unsafe(export_name = "f2k_export_GetCursorInfo")]
pub unsafe extern "system" fn get_cursor_info(info: *mut CursorInfo) -> u32 {
    if info.is_null() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    // SAFETY: the caller's structure.
    let mut out = unsafe { Out::new(info) };
    let mut asked = out.get();
    if asked.cb_size as usize != core::mem::size_of::<CursorInfo>() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    if failed_with(imports::get_cursor_info(&mut asked), imports::dos_error).is_none() {
        return 0;
    }
    out.set(asked);
    1
}

/// ClipCursor: the cursor kept in the caller's rectangle (cut to the screen), NULL freeing it;
/// FALSE with ERROR_ACCESS_DENIED for an inverted rectangle, the clip left as it was (the cursor
/// capture).
///
/// # Safety
///
/// The caller's RECT or null, as for the platform's.
#[unsafe(export_name = "f2k_export_ClipCursor")]
pub unsafe extern "system" fn clip_cursor(rect: *const Rect) -> u32 {
    // SAFETY: the caller's rectangle, when there is one.
    let rect = (!rect.is_null()).then(|| unsafe { rtl::edge::In::new(rect) }.read());
    failed_with(imports::clip_cursor(rect.as_ref()), imports::dos_error).is_some() as u32
}

/// GetClipCursor: the rectangle the cursor is kept in (the screen when nothing clips it) into the
/// caller's RECT; FALSE for a null one, which it does not touch (the cursor capture: no fault).
///
/// # Safety
///
/// The caller's RECT or null, as for the platform's.
#[unsafe(export_name = "f2k_export_GetClipCursor")]
pub unsafe extern "system" fn get_clip_cursor(rect: *mut Rect) -> u32 {
    if rect.is_null() {
        return 0;
    }
    let Some(clip) = failed_with(imports::get_clip_cursor(), imports::dos_error) else {
        return 0;
    };
    // SAFETY: the caller's RECT.
    unsafe { Out::new(rect) }.set(clip);
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::{CLIP, CURSORS, CURSOR_IMAGES, LAST_ERROR};

    const UNSET: u32 = 0xF2F2_F2F2;

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn arm() {
        LAST_ERROR.with(|error| error.set(UNSET));
    }

    /// The stock cursors: the system's, the same handle from either form; another id is 1813; a
    /// stock cursor by name is a stub.
    ///
    /// Pins: user32.LoadCursorA, user32.LoadCursorW
    #[test]
    fn the_stock_cursors_are_the_systems() {
        arm();
        // SAFETY: a resource id.
        let arrow = unsafe { load_cursor_a(0, 32512 as *const u8) };
        assert_ne!(arrow, 0);
        // SAFETY: a resource id.
        assert_eq!(unsafe { load_cursor_w(0, 32512 as *const u16) }, arrow);
        assert_eq!(last_error(), UNSET);
        // SAFETY: a resource id.
        assert_eq!(unsafe { load_cursor_a(0, 32767 as *const u8) }, 0);
        assert_eq!(last_error(), ERROR_RESOURCE_TYPE_NOT_FOUND);
        let name = [u16::from(b'X'), 0];
        // SAFETY: a NUL-terminated name.
        assert_eq!(unsafe { load_cursor_w(0, name.as_ptr()) }, 0);
        assert_eq!(last_error(), rtl::winerror::ERROR_CALL_NOT_IMPLEMENTED);
    }

    /// CreateCursor hands the kernel its size, hotspot and bits; a size of 0 is refused.
    ///
    /// Pins: user32.CreateCursor, user32.DestroyCursor
    #[test]
    fn a_created_cursor_carries_its_bits() {
        let and = [0x0Fu8; 128];
        let xor = [0xF0u8; 128];
        // SAFETY: the planes, 32 rows of 4 bytes.
        let cursor = unsafe { create_cursor(0, 3, 4, 32, 32, and.as_ptr(), xor.as_ptr()) };
        assert_ne!(cursor, 0);
        let data = CURSORS.with(|cursors| *cursors.borrow().last().unwrap());
        assert_eq!((data.hotspot_x, data.hotspot_y, data.shared), (3, 4, 0));
        let (handle, bytes) = CURSOR_IMAGES.with(|kept| kept.borrow().last().unwrap().clone());
        assert_eq!(handle, cursor);
        let image = rtl::icon::image::Image::parse(&bytes).unwrap();
        assert_eq!((image.width(), image.header.mask_rows()), (32, 64));
        let bits = image.pointer_bits();
        assert_eq!((bits.and[0], bits.xor[31]), (0x0F0F_0F0F, 0xF0F0_F0F0));
        arm();
        // SAFETY: as above.
        assert_eq!(
            unsafe { create_cursor(0, 0, 0, 0, 32, and.as_ptr(), xor.as_ptr()) },
            0
        );
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        assert_eq!(destroy_cursor(cursor), 1);
        arm();
        assert_eq!(destroy_cursor(0x1234), 0);
        assert_eq!(last_error(), rtl::winerror::ERROR_INVALID_CURSOR_HANDLE);
    }

    /// GetCursorInfo checks the structure's size (the cursor capture's 0 and 40: 87).
    ///
    /// Pins: user32.GetCursorInfo
    #[test]
    fn the_cursor_info_wants_its_size() {
        for size in [0, 40] {
            let mut info = CursorInfo {
                cb_size: size,
                ..CursorInfo::default()
            };
            arm();
            // SAFETY: the test's structure.
            assert_eq!(unsafe { get_cursor_info(&mut info) }, 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        }
        let mut info = CursorInfo {
            cb_size: 20,
            ..CursorInfo::default()
        };
        // SAFETY: the test's structure.
        assert_eq!(unsafe { get_cursor_info(&mut info) }, 1);
        assert_eq!(info.cb_size, 20);
    }

    /// ClipCursor hands the rectangle on (NULL frees it); GetClipCursor answers it, the screen
    /// with none, and FALSE for a null RECT.
    ///
    /// Pins: user32.ClipCursor, user32.GetClipCursor
    #[test]
    fn the_clip_goes_to_the_kernel() {
        let rect = Rect::new(160, 120, 320, 240);
        // SAFETY: the test's rectangle.
        assert_eq!(unsafe { clip_cursor(&rect) }, 1);
        assert_eq!(CLIP.with(|clip| clip.get()), Some(rect));
        let mut got = Rect::default();
        // SAFETY: the test's rectangle.
        assert_eq!(unsafe { get_clip_cursor(&mut got) }, 1);
        assert_eq!(got, rect);
        // SAFETY: null pointers.
        assert_eq!(unsafe { clip_cursor(core::ptr::null()) }, 1);
        // SAFETY: as above.
        assert_eq!(unsafe { get_clip_cursor(core::ptr::null_mut()) }, 0);
        // SAFETY: the test's rectangle.
        assert_eq!(unsafe { get_clip_cursor(&mut got) }, 1);
        assert_eq!(got, crate::imports::host::SCREEN);
    }
}
