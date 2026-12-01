use std::boxed::Box;

use super::*;
use crate::status::STATUS_INVALID_PARAMETER;

const OWNER: Owner = 3;

fn table() -> (Box<CursorTable>, Box<UserHandles>) {
    let mut boxed = Box::<CursorTable>::new_uninit();
    let mut handles = Box::<UserHandles>::new_uninit();
    // SAFETY: the boxes' memory, valid and aligned, written whole before it is assumed.
    unsafe {
        CursorTable::write_empty(boxed.as_mut().into());
        UserHandles::write_empty(handles.as_mut().into());
        (boxed.assume_init(), handles.assume_init())
    }
}

fn icon(module: u32, resource: u32) -> CursorData {
    CursorData {
        is_icon: 1,
        width: 32,
        height: 32,
        hotspot_x: 16,
        hotspot_y: 16,
        bits_per_pixel: 4,
        module,
        resource,
        shared: 1,
    }
}

const ICON: u32 = RT_ICON as u32;
const CURSOR: u32 = RT_CURSOR as u32;

/// LoadIcon's records: made empty, filled in, found again by resource and size, the process's
/// own; gone at its end.
#[test]
fn shared_icons_are_found_again() {
    let (mut t, mut h) = table();
    let handle = t.create_empty(&mut h, OWNER).unwrap();
    assert_eq!(t.process_records(), 1);
    t.set_data(&h, OWNER, handle, &icon(0x40_0000, 0x40_A000), None)
        .unwrap();
    assert_eq!(
        t.set_data(&h, OWNER + 1, handle, &icon(1, 2), None),
        Err(INVALID_CURSOR_HANDLE)
    );
    assert_eq!(
        t.find_existing(OWNER, 0x40_0000, 0x40_A000, 32, 32, ICON),
        Some(handle)
    );
    assert_eq!(
        t.find_existing(OWNER, 0x40_0000, 0x40_A000, 16, 16, ICON),
        None
    );
    assert_eq!(
        t.find_existing(OWNER, 0x40_0000, 0x40_A000, 32, 32, CURSOR),
        None
    );
    assert_eq!(
        t.find_existing(OWNER + 1, 0x40_0000, 0x40_A000, 32, 32, ICON),
        None
    );
    let id = t.validate(&h, handle).unwrap();
    assert!(t.is_icon(id));
    t.destroy_by(&mut h, OWNER, id);
    assert_eq!(t.validate(&h, handle), Some(id), "a shared icon stays");
    let (secret, _) = t.make(&mut h, true, true).unwrap();
    t.destroy_owner(&mut h, OWNER);
    assert_eq!(t.validate(&h, handle), None);
    assert_eq!(t.process_records(), 0);
    assert!(
        t.validate(&h, t.handle_of(Some(secret))).is_some(),
        "the class registry's own"
    );
}

/// More records than the old fixed table's 128, each its own; a destroyed one's id and handle
/// name nothing, its lock and handle read as none, and the next record takes the lowest free
/// slot with its count moved on; a process's end takes all of its own.
#[test]
fn the_table_grows_and_a_destroyed_id_names_nothing() {
    let (mut t, mut h) = table();
    let made: Vec<_> = (0..200)
        .map(|_| t.create_empty(&mut h, OWNER).unwrap())
        .collect();
    assert_eq!(t.process_records(), 200);
    let ids: Vec<_> = made
        .iter()
        .map(|&handle| t.validate(&h, handle).unwrap())
        .collect();
    let (first, last) = (ids[0], ids[199]);
    t.destroy_by(&mut h, OWNER, last);
    t.destroy_by(&mut h, OWNER, first);
    assert_eq!(t.validate(&h, made[0]), None);
    assert_eq!(t.handle_of(Some(first)), 0);
    t.lock(first);
    assert_eq!(t.locks(first), 0, "a destroyed record's locks are nobody's");
    let again = t.create_empty(&mut h, OWNER).unwrap();
    let id = t.validate(&h, again).unwrap();
    assert_eq!((id.index, id.uniq), (first.index, first.uniq + 1));
    assert_eq!(t.locks(id), 0);
    assert_eq!(
        t.validate(&h, made[0]),
        None,
        "the old handle is not the new"
    );
    assert_eq!(
        t.handle_of(Some(CursorId::new(id.index, 0))),
        0,
        "a forged id"
    );
    t.destroy_owner(&mut h, OWNER);
    assert_eq!(t.process_records(), 0);
}

/// The stock cursors and icons: the system's records, each of its own handle, found with the
/// module 0 by their id and kind (IDC_ARROW's and IDI_APPLICATION's ids are the same), and
/// never destroyed. A copy of one (CopyIcon's) is the process's, and DestroyIcon takes it.
#[test]
fn the_stock_ones_are_records_of_their_own() {
    let (mut t, mut h) = table();
    assert!(t.make_stock(&mut h));
    let arrow = t.find_existing(OWNER, 0, 32512, 32, 32, CURSOR).unwrap();
    let application = t.find_existing(OWNER, 0, 32512, 32, 32, ICON).unwrap();
    assert_ne!(arrow & 0xFFFF, application & 0xFFFF);
    assert_eq!(t.find_existing(OWNER, 0, 32767, 32, 32, CURSOR), None);
    assert_eq!(t.process_records(), 0);
    let id = t.validate(&h, application).unwrap();
    t.destroy_by(&mut h, OWNER, id);
    assert_eq!(t.validate(&h, application), Some(id));

    let copy = t.create_empty(&mut h, OWNER).unwrap();
    let data = CursorData {
        shared: 0,
        ..t.data(id)
    };
    t.set_data(&h, OWNER, copy, &data, None).unwrap();
    assert_eq!(
        t.find_existing(OWNER, 0, 32512, 32, 32, ICON),
        Some(application),
        "the copy is no shared icon"
    );
    let copy_id = t.validate(&h, copy).unwrap();
    t.destroy_by(&mut h, OWNER + 1, copy_id);
    assert!(
        t.validate(&h, copy).is_some(),
        "another process's copy stays"
    );
    t.destroy_by(&mut h, OWNER, copy_id);
    assert_eq!(t.validate(&h, copy), None);
}

/// An image handed in is kept and handed out as it was, the pointer's view made of it; a class's
/// small icon is the image stretched to 16 by 16; a stock cursor hands out the pointer's own image
/// of its id, and its hotspot is the capture's 10, 10.
#[test]
fn images_are_kept_copied_and_made_of_the_stock_cursors() {
    let (mut t, mut h) = table();
    assert!(t.make_stock(&mut h));
    let handle = t.create_empty(&mut h, OWNER).unwrap();
    let mut bits = rtl::icon::CursorBits::CLEAR;
    bits.and[0] = 0;
    bits.xor[0] = 0xFFFF_0000;
    bits.xor[1] = 0xFFFF_0000;
    let data = CursorData {
        width: 32,
        height: 32,
        hotspot_x: 3,
        hotspot_y: 4,
        ..icon(0, 0)
    };
    let image = image_of(&bits);
    let bytes = image.clone();
    t.set_data(&h, OWNER, handle, &data, Some(image)).unwrap();
    let id = t.validate(&h, handle).unwrap();
    assert_eq!(t.image_len(id), bytes.len());
    let mut out = std::vec![0u8; bytes.len()];
    t.write_image_bytes(id, &mut out);
    assert_eq!(out, bytes);
    let shape = t.image(id).unwrap();
    assert_eq!(
        (shape.hotspot, shape.and[0], shape.xor[0]),
        ((3, 4), 0, 0xFFFF_0000)
    );
    assert_eq!(
        t.set_data(&h, OWNER, handle, &data, Some(std::vec![0u8; 20])),
        Err(STATUS_INVALID_PARAMETER)
    );

    let small = t.copy_image(&mut h, id, true).unwrap();
    assert_eq!((t.data(small).width, t.data(small).hotspot_x), (16, 8));
    let mut out = std::vec![0u8; t.image_len(small)];
    t.write_image_bytes(small, &mut out);
    let small = ImageBytes::parse(&out).unwrap();
    assert_eq!((small.width(), small.height()), (16, 16));
    assert_eq!(small.xor(7, 0), 0xFF_FFFF);
    assert_eq!(small.xor(8, 0), 0);

    let arrow = t.find_existing(OWNER, 0, 32512, 32, 32, CURSOR).unwrap();
    let arrow = t.validate(&h, arrow).unwrap();
    assert_eq!((t.data(arrow).hotspot_x, t.data(arrow).hotspot_y), (10, 10));
    let mut out = std::vec![0u8; t.image_len(arrow)];
    t.write_image_bytes(arrow, &mut out);
    let made = ImageBytes::parse(&out).unwrap();
    assert_eq!((made.width(), made.header.mask_rows()), (32, 64));
    let application = t.find_existing(OWNER, 0, 32512, 32, 32, ICON).unwrap();
    assert_eq!(t.image_len(t.validate(&h, application).unwrap()), 0);
}

/// SetSystemCursor: the stock cursor takes the program's image, its cursor destroyed; an id naming
/// no stock cursor and a handle naming none are refused.
#[test]
fn a_system_cursor_takes_a_programs_image() {
    let (mut t, mut h) = table();
    assert!(t.make_stock(&mut h));
    let handle = t.create_empty(&mut h, OWNER).unwrap();
    let mut bits = rtl::icon::CursorBits::CLEAR;
    bits.and[5] = 0;
    let data = CursorData {
        is_icon: 0,
        ..icon(0, 0)
    };
    t.set_data(&h, OWNER, handle, &data, Some(image_of(&bits)))
        .unwrap();
    assert_eq!(
        t.set_system_cursor(&mut h, OWNER, handle, 1),
        Err(STATUS_INVALID_PARAMETER)
    );
    assert_eq!(
        t.set_system_cursor(&mut h, OWNER, 0x1234, 32512),
        Err(INVALID_CURSOR_HANDLE)
    );
    t.set_system_cursor(&mut h, OWNER, handle, 32512).unwrap();
    assert_eq!(t.validate(&h, handle), None);
    let arrow = t.find_existing(OWNER, 0, 32512, 32, 32, CURSOR).unwrap();
    let arrow = t.validate(&h, arrow).unwrap();
    assert_eq!(t.image(arrow).unwrap().and[5], 0);
}
