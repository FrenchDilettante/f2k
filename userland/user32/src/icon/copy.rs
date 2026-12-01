//! CopyImage and CopyIcon: a new icon, cursor or bitmap of another's image.
//!
//! As the icons capture shows Windows 2000's:
//!
//! - an icon's or cursor's copy is a new one of the process's own, of the same kind, monochrome or
//!   not (LR_MONOCHROME: monochrome), at `cx` by `cy` (0: the source's), its image stretched (each
//!   pixel the one under its center: the capture's 32 by 32 icon copied to 16 by 16, with or
//!   without LR_COPYFROMRESOURCE, is the 8-bit image shrunk, not the group's 16 by 16 one: an icon
//!   LoadImage loaded unshared keeps no resource to go back to); a stretch leaves the last error
//!   ERROR_INVALID_HANDLE;
//! - LR_COPYRETURNORG answers the source itself when the copy would be the same (the same size, not
//!   LR_MONOCHROME); LR_COPYDELETEORG destroys the source once the copy is made;
//! - a handle naming no icon is NULL with ERROR_INVALID_CURSOR_HANDLE, a type that is none NULL
//!   with ERROR_INVALID_PARAMETER;
//! - a bitmap's copy is a device-dependent bitmap of the screen's format (LR_MONOCHROME: a
//!   monochrome one; LR_CREATEDIBSECTION: a DIB section, the last error ERROR_NOT_ENOUGH_MEMORY as
//!   CreateDIBSection leaves it), its pixels the source's stretched.
//!
//! LR_COPYFROMRESOURCE goes back to nothing: F2K's icons keep no resource to reload from but a
//! shared one's group, which a copy of the same size needs no reloading of (seam: a shared icon
//! copied to another size is stretched, not reloaded).

use rtl::dib::{BitmapInfoHeader, COLORONCOLOR, HEADER_SIZE, SRCCOPY};
use rtl::icon::CursorData;
use rtl::pod::Pod;
use rtl::user::{IMAGE_BITMAP, IMAGE_CURSOR, IMAGE_ICON};
use rtl::winerror::{ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER};

use super::image::{self, dib_info};
use super::{LR_COPYDELETEORG, LR_COPYRETURNORG, LR_CREATEDIBSECTION, LR_MONOCHROME, STRETCHED};
use crate::failed;
use crate::imports::{self, HeapBlock};

/// CopyImage: a copy of the icon, cursor or bitmap `handle` as `flags` ask (see the module notes);
/// NULL with the last error when there is none.
#[unsafe(export_name = "f2k_export_CopyImage")]
pub extern "system" fn copy_image(handle: usize, kind: u32, cx: i32, cy: i32, flags: u32) -> usize {
    let copied = match kind {
        IMAGE_ICON | IMAGE_CURSOR => copy_icon(handle, cx, cy, flags),
        IMAGE_BITMAP => copy_bitmap(handle, cx, cy, flags),
        _ => failed(ERROR_INVALID_PARAMETER),
    };
    let Some(copied) = copied else {
        return 0;
    };
    if flags & LR_COPYDELETEORG != 0 && copied != handle {
        match kind {
            IMAGE_BITMAP => imports::delete_object(handle),
            _ => {
                let _ = imports::destroy_cursor(handle);
            }
        }
    }
    copied
}

/// The copy of the icon or cursor `icon` (CopyImage's, CopyIcon's at 0 by 0 and no flags).
pub fn copy_icon(icon: usize, cx: i32, cy: i32, flags: u32) -> Option<usize> {
    let (data, made) = image::of_record(icon)?;
    let source = made.image();
    let width = if cx > 0 { cx } else { source.width() };
    let height = if cy > 0 { cy } else { source.height() };
    let mono = flags & LR_MONOCHROME != 0;
    let same = (width, height) == (source.width(), source.height());
    if flags & LR_COPYRETURNORG != 0 && same && !mono {
        return Some(icon);
    }
    let copy = made.stretched(width, height, mono)?;
    if !same {
        imports::set_last_error(STRETCHED);
    }
    let (hotspot_x, hotspot_y) = match data.is_icon {
        0 => (
            data.hotspot_x * width / source.width(),
            data.hotspot_y * height / source.height(),
        ),
        _ => (width / 2, height / 2),
    };
    let data = CursorData {
        is_icon: data.is_icon,
        width,
        height,
        hotspot_x,
        hotspot_y,
        bits_per_pixel: if copy.image().color().is_some() {
            32
        } else {
            1
        },
        ..CursorData::default()
    };
    image::make(&data, Some(&copy))
}

/// The copy of the bitmap `bitmap` (see the module notes).
fn copy_bitmap(bitmap: usize, cx: i32, cy: i32, flags: u32) -> Option<usize> {
    let Some((own_width, own_height)) = imports::bitmap_size(bitmap) else {
        return failed(ERROR_INVALID_HANDLE);
    };
    let width = if cx > 0 { cx } else { own_width };
    let height = if cy > 0 { cy } else { own_height };
    let same = (width, height) == (own_width, own_height);
    if flags & (LR_COPYRETURNORG | LR_MONOCHROME | LR_CREATEDIBSECTION) == LR_COPYRETURNORG && same
    {
        return Some(bitmap);
    }
    let before = imports::last_error();
    // The source's pixels, as a 32-bit top-down DIB.
    let mut pixels = HeapBlock::new(4 * own_width as usize * own_height as usize)?;
    let mut info = dib_info(own_width, own_height, 32);
    let reader = imports::create_compatible_dc(0)?;
    imports::get_di_bits(
        reader,
        bitmap,
        own_height as u32,
        pixels.bytes_mut(),
        &mut info,
    );
    imports::delete_dc(reader);
    let made = if flags & LR_MONOCHROME != 0 {
        imports::create_bitmap(width, height, 1, None)
    } else if flags & LR_CREATEDIBSECTION != 0 {
        let header = BitmapInfoHeader {
            size: HEADER_SIZE,
            width,
            height,
            planes: 1,
            bit_count: 32,
            ..BitmapInfoHeader::default()
        };
        imports::create_dib_section(header.as_bytes()).map(|(section, _)| section)
    } else {
        let screen = imports::get_dc(0).ok()? as usize;
        let made = imports::create_compatible_bitmap(screen, width, height);
        imports::delete_dc(screen);
        made
    }?;
    let error = match flags & LR_CREATEDIBSECTION {
        0 => before,
        _ => imports::last_error(),
    };
    if let Some(writer) = imports::create_compatible_dc(0) {
        let old = imports::select_object(writer, made);
        let mode = imports::set_stretch_blt_mode(writer, COLORONCOLOR);
        let to = (0, 0, width, height);
        let info = dib_info(own_width, own_height, 32);
        imports::stretch_di_bits(
            writer,
            to,
            (own_width, own_height),
            pixels.bytes(),
            &info[..40],
            SRCCOPY,
        );
        imports::set_stretch_blt_mode(writer, mode);
        if let Some(old) = old {
            imports::select_object(writer, old);
        }
        imports::delete_dc(writer);
    }
    imports::set_last_error(if same { error } else { STRETCHED });
    Some(made)
}
