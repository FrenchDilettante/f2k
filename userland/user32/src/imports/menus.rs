//! win32k's menu, accelerator, cursor and icon services.

use rtl::accel::Accel;
use rtl::icon::CursorData;
use rtl::menu::{MenuItemAnswer, MenuItemInfoW};
use rtl::pod::Pod;
use rtl::status::{checked, written, NtStatus};
use rtl::user::Msg;

use super::raw;

/// NtUserCallNoParam: the routine `routine` (rtl::user's NO_PARAM_*): its result.
pub fn call_no_param(routine: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|result| unsafe { raw::NtUserCallNoParam(routine, result) })
}

/// NtUserThunkedMenuItemInfo's insertion or change (rtl::menu's MENU_ITEM_INSERT, MENU_ITEM_SET):
/// the item `info` describes, before or on the item `item` names in `menu` (MF_BYPOSITION in
/// `flags`), its text `text` (`info`'s cch its length).
pub fn set_menu_item(
    menu: usize,
    item: u32,
    flags: u32,
    operation: u32,
    info: &MenuItemInfoW,
    text: &[u16],
) -> Result<(), NtStatus> {
    let mut copy = *info;
    copy.cch = text.len() as u32;
    let at = if text.is_empty() {
        core::ptr::null()
    } else {
        text.as_ptr()
    };
    // SAFETY: the kernel reads the local structure and the text, as many units as its cch says,
    // through its fault-tolerant copies.
    checked(unsafe {
        raw::NtUserThunkedMenuItemInfo(
            menu,
            item,
            flags,
            operation,
            copy.as_bytes_mut().as_mut_ptr(),
            at,
        )
    })
}

/// NtUserThunkedMenuItemInfo's queries (rtl::menu's MENU_ITEM_QUERY, MENU_QUERY): the item `item`
/// names in `menu`, or the menu, into `answer`.
pub fn query_menu(
    menu: usize,
    item: u32,
    flags: u32,
    operation: u32,
    answer: &mut MenuItemAnswer,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the local answer.
    checked(unsafe {
        raw::NtUserThunkedMenuItemInfo(
            menu,
            item,
            flags,
            operation,
            answer.as_bytes_mut().as_mut_ptr(),
            core::ptr::null(),
        )
    })
}

/// NtUserDestroyMenu: `menu` and its popups destroyed.
pub fn destroy_menu(menu: usize) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserDestroyMenu(menu) })
}

/// NtUserCheckMenuItem: CheckMenuItem's change; the item's previous check.
pub fn check_menu_item(menu: usize, item: u32, check: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|previous| unsafe { raw::NtUserCheckMenuItem(menu, item, check, previous) })
}

/// NtUserEnableMenuItem: EnableMenuItem's change; the item's previous enabling bits.
pub fn enable_menu_item(menu: usize, item: u32, enable: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|previous| unsafe { raw::NtUserEnableMenuItem(menu, item, enable, previous) })
}

/// NtUserSetMenu: the window's menu set (0: none).
pub fn set_menu(window: usize, menu: usize) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserSetMenu(window, menu, 1) })
}

/// NtUserRemoveMenu (`delete` false) or NtUserDeleteMenu: the item taken out of its menu, the
/// popup it opens kept or destroyed.
pub fn remove_menu(menu: usize, position: u32, flags: u32, delete: bool) -> Result<(), NtStatus> {
    let call = if delete {
        raw::NtUserDeleteMenu
    } else {
        raw::NtUserRemoveMenu
    };
    // SAFETY: no pointers.
    checked(unsafe { call(menu, position, flags) })
}

/// NtUserSetMenuDefaultItem: the menu's default item set (u32::MAX: none).
pub fn set_menu_default_item(menu: usize, item: u32, by_position: bool) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserSetMenuDefaultItem(menu, item, by_position as u32) })
}

/// NtUserGetSystemMenu: the window's copy of the system menu (0 for none yet), `made` attached as
/// the copy when it has none; with `revert`, the copy destroyed (0).
pub fn get_system_menu(window: usize, revert: bool, made: usize) -> Result<usize, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|menu| unsafe { raw::NtUserGetSystemMenu(window, revert as u32, made, menu) })
        .map(|menu| menu as usize)
}

/// NtUserCreateAcceleratorTable: a table of `entries`, or with `resource` (its data's address in
/// the module `module`) the one loaded from it before; its handle.
pub fn create_accelerator_table(
    entries: &[Accel],
    module: usize,
    resource: usize,
) -> Result<usize, NtStatus> {
    // SAFETY: the kernel reads the entries, as many as the count says, and writes the local.
    written(|table| unsafe {
        raw::NtUserCreateAcceleratorTable(
            entries.as_ptr(),
            entries.len() as u32,
            module,
            resource,
            table,
        )
    })
    .map(|table| table as usize)
}

/// NtUserCopyAcceleratorTable: with no buffer the table's entry count; else as many of its entries
/// as `entries` holds into it, their number.
pub fn copy_accelerator_table(
    table: usize,
    entries: Option<&mut [Accel]>,
) -> Result<u32, NtStatus> {
    let (at, count) = match entries {
        Some(entries) => (entries.as_mut_ptr(), entries.len() as u32),
        None => (core::ptr::null_mut(), 0),
    };
    // SAFETY: the kernel writes at most `count` entries of the buffer, and the local.
    written(|copied| unsafe { raw::NtUserCopyAcceleratorTable(table, at, count, copied) })
}

/// NtUserDestroyAcceleratorTable: the table's load count down; whether it was destroyed.
pub fn destroy_accelerator_table(table: usize) -> Result<bool, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|destroyed| unsafe { raw::NtUserDestroyAcceleratorTable(table, destroyed) })
        .map(|destroyed| destroyed != 0)
}

/// NtUserTranslateAccelerator: `msg` translated for `window` through `table`; whether it was an
/// accelerator (the messages it sent queued for the window's thread).
pub fn translate_accelerator(window: usize, table: usize, msg: &Msg) -> Result<bool, NtStatus> {
    // SAFETY: the kernel reads the local MSG and writes the local answer.
    written(|translated| unsafe { raw::NtUserTranslateAccelerator(window, table, msg, translated) })
        .map(|translated| translated != 0)
}

/// NtUserFindExistingCursorIcon: the shared icon or cursor (`kind` RT_ICON or RT_CURSOR) loaded
/// from the module's resource at `width` by `height`, or with the module 0 the stock one of the
/// IDC_ or IDI_ id `resource`; 0 for none.
pub fn find_existing_cursor_icon(
    module: usize,
    resource: usize,
    width: i32,
    height: i32,
    kind: u16,
) -> Result<usize, NtStatus> {
    let size = (width as u16 as u32) | ((height as u16 as u32) << 16);
    // SAFETY: the kernel writes the local.
    written(|cursor| unsafe {
        raw::NtUserFindExistingCursorIcon(module, resource, size, u32::from(kind), cursor)
    })
    .map(|cursor: u32| cursor as usize)
}

/// NtUserSetCursorIconData: the empty record `cursor` filled in from `data`, and its image from
/// `image` (rtl::icon::image's bytes; none for a record without).
pub fn set_cursor_icon_data(
    cursor: usize,
    data: &CursorData,
    image: Option<&[u8]>,
) -> Result<(), NtStatus> {
    let (at, length) = image.map_or((core::ptr::null(), 0), |b| (b.as_ptr(), b.len() as u32));
    // SAFETY: the kernel reads the local structure and the image's bytes, ours for the call.
    checked(unsafe { raw::NtUserSetCursorIconData(cursor, data, at, length) })
}

/// NtUserGetIconInfo: what the cursor or icon `cursor` holds.
pub fn get_icon_info(cursor: usize) -> Result<CursorData, NtStatus> {
    let mut needed = 0u32;
    // SAFETY: the kernel writes the local structure and the count; no image asked for.
    written(|data| unsafe {
        raw::NtUserGetIconInfo(cursor, data, core::ptr::null_mut(), 0, &raw mut needed)
    })
}

/// NtUserGetIconInfo with the image: what `cursor` holds and its image's bytes (none for a record
/// without one), in a block of the process heap.
pub fn get_icon_image(cursor: usize) -> Result<(CursorData, Option<super::HeapBlock>), NtStatus> {
    let mut needed = 0u32;
    // SAFETY: as in `get_icon_info`.
    let data = written(|data| unsafe {
        raw::NtUserGetIconInfo(cursor, data, core::ptr::null_mut(), 0, &raw mut needed)
    })?;
    if needed == 0 {
        return Ok((data, None));
    }
    let Some(mut block) = super::HeapBlock::new(needed as usize) else {
        return Ok((data, None));
    };
    let bytes = block.bytes_mut();
    let mut again = 0u32;
    // SAFETY: the kernel writes the local structure, the count and at most the block's bytes.
    let data = written(|data| unsafe {
        raw::NtUserGetIconInfo(cursor, data, bytes.as_mut_ptr(), needed, &raw mut again)
    })?;
    Ok((data, (again == needed).then_some(block)))
}

/// NtUserSetSystemCursor: the stock cursor of the OCR_ id `id` given `cursor`'s image, `cursor`
/// destroyed.
pub fn set_system_cursor(cursor: usize, id: u32) -> Result<(), NtStatus> {
    // SAFETY: no memory.
    checked(unsafe { raw::NtUserSetSystemCursor(cursor, id) })
}

/// NtUserDestroyCursor: the cursor or icon `cursor` destroyed (a shared one stays).
pub fn destroy_cursor(cursor: usize) -> Result<(), NtStatus> {
    // SAFETY: a handle, no memory.
    checked(unsafe { raw::NtUserDestroyCursor(cursor) })
}
