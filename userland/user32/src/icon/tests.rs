use rtl::icon::image::{Image, ImageHeader};
use rtl::winerror::{ERROR_INVALID_CURSOR_HANDLE, ERROR_RESOURCE_TYPE_NOT_FOUND};

use super::*;
use crate::imports::host::{add_resource, CURSORS, CURSOR_IMAGES, LAST_ERROR, PROGRAM};

/// A 2 by 2 4-bit DIB of an RT_ICON: the VGA's colors 1, 2 / 3, 4 from the top, the top left
/// transparent.
fn dib() -> std::vec::Vec<u8> {
    let mut data = std::vec![0u8; 40];
    data[0] = 40;
    data[4] = 2;
    data[8] = 4;
    data[12] = 1;
    data[14] = 4;
    for rgb in rtl::dib::VGA_COLORS {
        data.extend_from_slice(&rtl::dib::quad_of_rgb(rgb));
    }
    data.extend_from_slice(&[0x34, 0, 0, 0, 0x12, 0, 0, 0]);
    data.extend_from_slice(&[0x00, 0, 0, 0, 0x80, 0, 0, 0]);
    data
}

/// A group icon of two images, 16 by 16 and 32 by 32 (each the 2 by 2 DIB), as resource 100.
fn add_icon() {
    let mut directory = std::vec![0, 0, 1, 0, 2, 0];
    for (side, id) in [(16u8, 1u16), (32, 2)] {
        directory.extend_from_slice(&[side, side, 16, 0, 1, 0, 4, 0]);
        directory.extend_from_slice(&744u32.to_le_bytes());
        directory.extend_from_slice(&id.to_le_bytes());
    }
    add_resource(PROGRAM, RT_GROUP_ICON, 100, &directory);
    add_resource(PROGRAM, RT_ICON, 1, &dib());
    add_resource(PROGRAM, RT_ICON, 2, &dib());
}

/// The last image handed to the kernel, read.
fn last_image() -> (usize, std::vec::Vec<u8>) {
    CURSOR_IMAGES.with(|kept| kept.borrow().last().unwrap().clone())
}

/// Stock icons are the system's, distinct from the stock cursors; a module's icon is made once
/// (its image the picked one stretched to 32 by 32) and shared after; a copy is the process's own,
/// not shared, of the same image; DestroyIcon refuses what is no icon.
///
/// Pins: user32.LoadIconW, user32.LoadIconA, user32.CopyIcon, user32.DestroyIcon
#[test]
fn icons_are_stock_or_shared() {
    // SAFETY: resource numbers.
    let (app, hand, cursor) = unsafe {
        (
            load_icon_w(0, 32512 as *const u16),
            load_icon_a(0, 32513 as *const u8),
            crate::cursor::load_cursor_w(0, 32512 as *const u16),
        )
    };
    assert!(app != 0 && hand != 0 && hand != app && app != cursor);
    // SAFETY: as above.
    assert_eq!(unsafe { load_icon_w(0, 12345 as *const u16) }, 0);
    assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_RESOURCE_TYPE_NOT_FOUND);
    add_icon();
    // SAFETY: as above.
    let (first, again) = unsafe {
        (
            load_icon_w(PROGRAM, 100 as *const u16),
            load_icon_a(PROGRAM, 100 as *const u8),
        )
    };
    assert_ne!(first, 0);
    assert_eq!(again, first);
    let made = CURSORS.with(|cursors| *cursors.borrow().last().unwrap());
    assert_eq!(
        (made.is_icon, made.width, made.bits_per_pixel, made.shared),
        (1, 32, 4, 1)
    );
    let (handle, bytes) = last_image();
    assert_eq!(handle, first);
    let image = Image::parse(&bytes).unwrap();
    assert_eq!((image.width(), image.header.is_color()), (32, true));
    assert!(image.and(0, 0) && !image.and(31, 31));
    assert_eq!(image.xor(31, 31), 0x000080);
    let copy = copy_icon(first);
    assert!(copy != 0 && copy != first);
    let copied = CURSORS.with(|cursors| *cursors.borrow().last().unwrap());
    assert_eq!((copied.is_icon, copied.width, copied.shared), (1, 32, 0));
    assert_eq!(last_image(), (copy, bytes));
    assert_eq!(destroy_icon(copy), 1);
    assert_eq!(destroy_icon(0x1234), 0);
    assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_INVALID_CURSOR_HANDLE);
    assert_eq!(copy_icon(0x1234), 0);
    assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_INVALID_CURSOR_HANDLE);
}

/// CreateIcon: one plane of one bit a monochrome icon (the mask twice as high), 32 bits a color
/// one, fIcon FALSE, the hotspot the center; a size of 0 is refused.
///
/// Pins: user32.CreateIcon
#[test]
fn created_icons_are_monochrome_or_color() {
    let and = [0x0Fu8, 0xFF, 0xFF, 0xFF];
    let xor = [0xF0u8, 0, 0, 0];
    // SAFETY: two rows of one word each.
    let mono = unsafe { create_icon(0, 16, 2, 1, 1, and.as_ptr(), xor.as_ptr()) };
    assert_ne!(mono, 0);
    let data = CURSORS.with(|cursors| *cursors.borrow().last().unwrap());
    assert_eq!((data.is_icon, data.hotspot_x, data.hotspot_y), (0, 8, 1));
    let bytes = last_image().1;
    let image = Image::parse(&bytes).unwrap();
    assert_eq!((image.header.mask_rows(), image.color()), (4, None));
    assert_eq!((image.and(0, 0), image.and(4, 0)), (false, true));
    assert_eq!(image.xor(0, 0), 0xFF_FFFF);
    let pixels = [0x0000_FF00u32; 2];
    let and = [0x80u8, 0, 0, 0];
    // SAFETY: one row of a word, one row of two 32-bit pixels.
    let color = unsafe { create_icon(0, 2, 1, 1, 32, and.as_ptr(), pixels.as_ptr().cast()) };
    assert_ne!(color, 0);
    let bytes = last_image().1;
    let image = Image::parse(&bytes).unwrap();
    assert_eq!(image.header, ImageHeader::new(2, 1, true));
    assert_eq!(image.xor(1, 0), 0x00FF00);
    // SAFETY: as above.
    assert_eq!(
        unsafe { create_icon(0, 0, 1, 1, 32, and.as_ptr(), pixels.as_ptr().cast()) },
        0
    );
}

/// LookupIconIdFromDirectoryEx reads the directory's ids; CreateIconFromResourceEx takes its two
/// versions and a DIB, stretching to the size asked with ERROR_INVALID_HANDLE left; a cursor's
/// hotspot comes first.
///
/// Pins: user32.LookupIconIdFromDirectory, user32.LookupIconIdFromDirectoryEx,
/// user32.CreateIconFromResource, user32.CreateIconFromResourceEx
#[test]
fn resources_make_icons() {
    let mut directory = std::vec![0u8, 0, 1, 0, 2, 0];
    for (side, id) in [(16u8, 7u16), (32, 9)] {
        directory.extend_from_slice(&[side, side, 16, 0, 1, 0, 4, 0, 0, 0, 0, 0]);
        directory.extend_from_slice(&id.to_le_bytes());
    }
    // SAFETY: the directory, whole.
    unsafe {
        assert_eq!(
            resource::lookup_icon_id_from_directory(directory.as_ptr(), 1),
            7
        );
        let ex = resource::lookup_icon_id_from_directory_ex;
        assert_eq!(ex(directory.as_ptr(), 1, 32, 32, 0), 9);
    }
    let data = dib();
    let size = data.len() as u32;
    let from = resource::create_icon_from_resource_ex;
    // SAFETY: the DIB's bytes.
    unsafe {
        assert_eq!(from(data.as_ptr(), size, 1, 0x0001_0000, 0, 0, 0), 0);
        LAST_ERROR.with(|e| e.set(0));
        assert_ne!(from(data.as_ptr(), size, 1, 0x0003_0000, 0, 0, 0), 0);
        assert_eq!(LAST_ERROR.with(|e| e.get()), 0);
        assert_eq!(Image::parse(&last_image().1).unwrap().width(), 2);
        assert_ne!(
            resource::create_icon_from_resource(data.as_ptr(), size, 1, 0x0003_0000),
            0
        );
        assert_eq!(LAST_ERROR.with(|e| e.get()), STRETCHED);
        assert_eq!(Image::parse(&last_image().1).unwrap().width(), 32);
        let zeros = [0u8; 64];
        assert_eq!(from(zeros.as_ptr(), 64, 1, 0x0003_0000, 0, 0, 0), 0);
    }
    let mut cursor = std::vec![1u8, 0, 1, 0];
    cursor.extend_from_slice(&data);
    // SAFETY: the cursor's bytes.
    assert_ne!(
        unsafe {
            from(
                cursor.as_ptr(),
                cursor.len() as u32,
                0,
                0x0003_0000,
                0,
                0,
                0,
            )
        },
        0
    );
    let made = CURSORS.with(|cursors| *cursors.borrow().last().unwrap());
    assert_eq!((made.is_icon, made.hotspot_x, made.hotspot_y), (0, 1, 1));
}

/// DrawIconEx: no icon is ERROR_INVALID_CURSOR_HANDLE, no DC ERROR_INVALID_HANDLE, no flag draws
/// nothing; DI_NORMAL ANDs the mask and XORs the image, either alone copies.
///
/// Pins: user32.DrawIconEx, user32.DrawIcon
#[test]
fn drawing_ands_then_xors() {
    use rtl::dib::{SRCAND, SRCCOPY, SRCINVERT};

    use crate::imports::host::STRETCHED as DRAWN;

    let data = dib();
    let from = resource::create_icon_from_resource_ex;
    // SAFETY: the DIB's bytes.
    let icon = unsafe { from(data.as_ptr(), data.len() as u32, 1, 0x0003_0000, 0, 0, 0) };
    let drawn = || DRAWN.with(|d| core::mem::take(&mut *d.borrow_mut()));
    drawn();
    assert_eq!(draw::draw_icon_ex(0x5C, 0, 0, 0x1234, 0, 0, 0, 0, 3), 0);
    assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_INVALID_CURSOR_HANDLE);
    assert_eq!(draw::draw_icon_ex(0, 0, 0, icon, 0, 0, 0, 0, 3), 0);
    assert_eq!(LAST_ERROR.with(|e| e.get()), 6);
    assert_eq!(draw::draw_icon_ex(0x5C, 0, 0, icon, 0, 0, 0, 0, 0), 1);
    assert!(drawn().is_empty());
    assert_eq!(draw::draw_icon_ex(0x5C, 0, 0, icon, 0, 0, 0, 0, 3), 1);
    assert_eq!(drawn(), [SRCAND, SRCINVERT]);
    assert_eq!(draw::draw_icon_ex(0x5C, 0, 0, icon, 0, 0, 0, 0, 1), 1);
    assert_eq!(drawn(), [SRCCOPY]);
    assert_eq!(draw::draw_icon(0x5C, 0, 0, icon), 1);
    assert_eq!(drawn(), [SRCAND, SRCINVERT]);
}

/// CopyImage: LR_COPYRETURNORG answers the icon itself at its size, a copy at another (the last
/// error ERROR_INVALID_HANDLE); a type that is none is ERROR_INVALID_PARAMETER.
///
/// Pins: user32.CopyImage
#[test]
fn copies_stretch() {
    let data = dib();
    let from = resource::create_icon_from_resource_ex;
    // SAFETY: the DIB's bytes.
    let icon = unsafe { from(data.as_ptr(), data.len() as u32, 1, 0x0003_0000, 0, 0, 0) };
    let copy = copy::copy_image;
    assert_eq!(copy(icon, 1, 0, 0, LR_COPYRETURNORG), icon);
    let other = copy(icon, 1, 4, 4, LR_COPYRETURNORG);
    assert!(other != 0 && other != icon);
    assert_eq!(LAST_ERROR.with(|e| e.get()), STRETCHED);
    assert_eq!(Image::parse(&last_image().1).unwrap().width(), 4);
    assert_eq!(copy(icon, 7, 0, 0, 0), 0);
    assert_eq!(
        LAST_ERROR.with(|e| e.get()),
        rtl::winerror::ERROR_INVALID_PARAMETER
    );
    assert_eq!(copy(0, 1, 0, 0, 0), 0);
    assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_INVALID_CURSOR_HANDLE);
}
