//! The stand-ins' accelerator tables, cursor and icon records, and keyboard.

use core::mem::size_of;
use std::cell::RefCell;
use std::vec::Vec;

use rtl::console::layout::{
    VK_CONTROL,
    VK_LCONTROL,
    VK_LMENU,
    VK_LSHIFT,
    VK_MENU,
    VK_RCONTROL,
    VK_RMENU,
    VK_RSHIFT,
    VK_SHIFT,
};
use rtl::status::*;
use rtl::user::*;

use super::*;

/// One of the stand-ins' accelerator tables: its entries, its resource, its loads.
#[derive(Clone, Debug, Default)]
pub struct HostTable {
    pub entries: Vec<rtl::accel::Accel>,
    pub resource: usize,
    pub loads: u32,
}

std::thread_local! {
    /// The accelerator tables, by handle (index + 1, tagged); the MSGs NtUserTranslateAccelerator
    /// was given, and what it answers.
    pub static TABLES: RefCell<Vec<Option<HostTable>>> = const { RefCell::new(Vec::new()) };
    pub static TRANSLATED: RefCell<Vec<Msg>> = const { RefCell::new(Vec::new()) };
    /// The thread's key state (a byte per key), and the INPUTs NtUserSendInput and the MSGs
    /// NtUserTranslateMessage were given.
    pub static KEYS: RefCell<[u8; 256]> = const { RefCell::new([0; 256]) };
    pub static INPUTS: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
    /// The system's asynchronous key state, as NtUserSendInput's keystrokes move it: each key's
    /// down bit, and its pressed-since-the-last-answer bit, a byte a key.
    pub static ASYNC: RefCell<([u8; 256], [u8; 256])> =
        const { RefCell::new(([0; 256], [0; 256])) };
    pub static CHARACTERS: RefCell<Vec<Msg>> = const { RefCell::new(Vec::new()) };
    /// The cursor records NtUserSetCursorIconData filled in, by handle (index + 1, tagged), and
    /// the images it was given, by handle.
    pub static CURSORS: RefCell<Vec<rtl::icon::CursorData>> = const { RefCell::new(Vec::new()) };
    pub static CURSOR_IMAGES: RefCell<Vec<(usize, Vec<u8>)>> =
        const { RefCell::new(Vec::new()) };
}

fn table_index(table: usize) -> Result<usize, u32> {
    let table = table as u32;
    if table & 0xFFFF_0000 != HOST_TABLE_TAG {
        return Err(INVALID_ACCEL_HANDLE);
    }
    let index = (table & 0xFFFF) as usize;
    TABLES.with(|tables| match tables.borrow().get(index.wrapping_sub(1)) {
        Some(Some(_)) => Ok(index - 1),
        _ => Err(INVALID_ACCEL_HANDLE),
    })
}

pub unsafe extern "system" fn NtUserCreateAcceleratorTable(
    entries: *const rtl::accel::Accel,
    count: u32,
    _module: usize,
    resource: usize,
    table: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let handle = TABLES.with(|tables| {
        let mut tables = tables.borrow_mut();
        if resource != 0 {
            if let Some(index) = tables
                .iter()
                .position(|t| t.as_ref().is_some_and(|t| t.resource == resource))
            {
                tables[index].as_mut().unwrap().loads += 1;
                return Some(index as u32 + 1 | HOST_TABLE_TAG);
            }
        }
        if count == 0 {
            return None;
        }
        // SAFETY: the caller's entries, `count` of them.
        let entries = unsafe { core::slice::from_raw_parts(entries, count as usize) }.to_vec();
        tables.push(Some(HostTable {
            entries,
            resource,
            loads: 1,
        }));
        Some(tables.len() as u32 | HOST_TABLE_TAG)
    });
    match handle {
        Some(handle) => {
            // SAFETY: the caller's out-pointer.
            unsafe { table.write(handle) };
            STATUS_SUCCESS
        }
        None => STATUS_INVALID_PARAMETER,
    }
}

pub unsafe extern "system" fn NtUserCopyAcceleratorTable(
    table: usize,
    entries: *mut rtl::accel::Accel,
    count: u32,
    copied: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let index = match table_index(table) {
        Ok(index) => index,
        Err(status) => return status,
    };
    TABLES.with(|tables| {
        let tables = tables.borrow();
        let source = &tables[index].as_ref().unwrap().entries;
        let n = if entries.is_null() {
            source.len()
        } else {
            let n = source.len().min(count as usize);
            for (at, entry) in source[..n].iter().enumerate() {
                // SAFETY: the caller's buffer of `count` entries.
                unsafe { entries.add(at).write_unaligned(*entry) };
            }
            n
        };
        // SAFETY: the caller's out-pointer.
        unsafe { copied.write(n as u32) };
    });
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserDestroyAcceleratorTable(
    table: usize,
    destroyed: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let index = match table_index(table) {
        Ok(index) => index,
        Err(status) => return status,
    };
    let gone = TABLES.with(|tables| {
        let mut tables = tables.borrow_mut();
        let entry = tables[index].as_mut().unwrap();
        entry.loads -= 1;
        if entry.loads == 0 {
            tables[index] = None;
            true
        } else {
            false
        }
    });
    // SAFETY: the caller's out-pointer.
    unsafe { destroyed.write(gone as u32) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserTranslateAccelerator(
    window: usize,
    table: usize,
    msg: *const Msg,
    translated: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let index = match table_index(table) {
        Ok(index) => index,
        Err(status) => return status,
    };
    // SAFETY: the caller's MSG.
    let msg = unsafe { msg.read() };
    TRANSLATED.with(|seen| seen.borrow_mut().push(msg));
    let found = window != 0
        && TABLES.with(|tables| {
            let tables = tables.borrow();
            let entries = &tables[index].as_ref().unwrap().entries;
            // The translation walks the entries up to the first carrying the last-entry flag.
            let end = entries
                .iter()
                .position(|entry| entry.virt & 0x80 != 0)
                .map_or(entries.len(), |at| at + 1);
            rtl::accel::find(
                &entries[..end],
                msg.message,
                msg.wparam,
                rtl::accel::Modifiers::default(),
            )
            .is_some()
        });
    // SAFETY: the caller's out-pointer.
    unsafe { translated.write(found as u32) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserFindExistingCursorIcon(
    module: usize,
    resource: usize,
    size: u32,
    kind: u32,
    cursor: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let is_icon = u32::from(kind == u32::from(rtl::icon::RT_ICON));
    // The system's stock ones: a record made at the first lookup of each.
    let stock = module == 0 && {
        let id = resource as u16;
        rtl::icon::STOCK_CURSORS.contains(&id) && is_icon == 0
            || rtl::icon::STOCK_ICONS.contains(&id) && is_icon == 1
    };
    let matches = |data: &rtl::icon::CursorData| {
        data.shared != 0
            && data.module == module as u32
            && data.resource == resource as u32
            && data.is_icon == is_icon
            && (data.width as u32 | (data.height as u32) << 16) == size
    };
    let found = CURSORS.with(|cursors| {
        let mut cursors = cursors.borrow_mut();
        if stock && !cursors.iter().any(matches) {
            cursors.push(rtl::icon::CursorData {
                is_icon,
                width: rtl::icon::ICON_SIZE,
                height: rtl::icon::ICON_SIZE,
                resource: resource as u32,
                shared: 1,
                ..rtl::icon::CursorData::default()
            });
        }
        cursors
            .iter()
            .position(matches)
            .map_or(0, |index| index as u32 + 1 | HOST_CURSOR_TAG)
    });
    // SAFETY: the caller's out-pointer.
    unsafe { cursor.write(found) };
    STATUS_SUCCESS
}

/// The record `cursor` names: its index.
pub(super) fn cursor_index(cursor: usize) -> Option<usize> {
    let index = (cursor & 0xFFFF).wrapping_sub(1);
    let live = CURSORS.with(|cursors| index < cursors.borrow().len());
    (cursor as u32 & 0xFFFF_0000 == HOST_CURSOR_TAG && live).then_some(index)
}

pub unsafe extern "system" fn NtUserGetIconInfo(
    cursor: usize,
    data: *mut rtl::icon::CursorData,
    image: *mut u8,
    length: u32,
    needed: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let Some(index) = cursor_index(cursor) else {
        return INVALID_CURSOR_HANDLE;
    };
    // SAFETY: the caller's out-pointer.
    CURSORS.with(|cursors| unsafe { data.write(cursors.borrow()[index]) });
    let bytes = CURSOR_IMAGES.with(|kept| {
        let kept = kept.borrow();
        kept.iter()
            .rev()
            .find(|(h, _)| *h == cursor)
            .map(|(_, b)| b.clone())
    });
    let bytes = bytes.unwrap_or_default();
    if !image.is_null() && bytes.len() <= length as usize {
        // SAFETY: the caller's buffer of `length` bytes.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), image, bytes.len()) };
    }
    // SAFETY: the caller's out-pointer.
    unsafe { needed.write(bytes.len() as u32) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserSetSystemCursor(cursor: usize, _id: u32) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    match cursor_index(cursor) {
        Some(_) => STATUS_SUCCESS,
        None => INVALID_CURSOR_HANDLE,
    }
}

pub unsafe extern "system" fn NtUserDestroyCursor(cursor: usize) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    match cursor_index(cursor) {
        Some(_) => STATUS_SUCCESS,
        None => INVALID_CURSOR_HANDLE,
    }
}

pub unsafe extern "system" fn NtUserSetCursorIconData(
    cursor: usize,
    data: *const rtl::icon::CursorData,
    image: *const u8,
    length: u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    // SAFETY: the caller's structure.
    let data = unsafe { data.read() };
    if !image.is_null() {
        // SAFETY: the caller's bytes.
        let bytes = unsafe { core::slice::from_raw_parts(image, length as usize) }.to_vec();
        CURSOR_IMAGES.with(|kept| kept.borrow_mut().push((cursor, bytes)));
    }
    CURSORS.with(|cursors| {
        let mut cursors = cursors.borrow_mut();
        match cursors.get_mut((cursor & 0xFFFF).wrapping_sub(1)) {
            Some(slot) if cursor as u32 & 0xFFFF_0000 == HOST_CURSOR_TAG => {
                *slot = data;
                STATUS_SUCCESS
            }
            _ => INVALID_CURSOR_HANDLE,
        }
    })
}

/// A side's modifier key: its generic key and the two sides' keys.
fn modifier_sides(vk: u8) -> Option<(u8, u8, u8)> {
    match vk {
        VK_LSHIFT | VK_RSHIFT => Some((VK_SHIFT, VK_LSHIFT, VK_RSHIFT)),
        VK_LCONTROL | VK_RCONTROL => Some((VK_CONTROL, VK_LCONTROL, VK_RCONTROL)),
        VK_LMENU | VK_RMENU => Some((VK_MENU, VK_LMENU, VK_RMENU)),
        _ => None,
    }
}

/// The system's asynchronous key state after the key `vk` goes down or up, as a keystroke of a
/// named virtual key moves it: the key's down bit, a side's taking its generic key with it, and on
/// a key-down the pressed-since-the-last-answer bits of the key and its generic one.
fn async_press(state: &mut ([u8; 256], [u8; 256]), vk: u8, down: bool) {
    let (down_bits, recent) = state;
    let set_down = |bits: &mut [u8; 256], key: u8, down: bool| {
        if down {
            bits[key as usize] |= 0x80;
        } else {
            bits[key as usize] &= !0x80;
        }
    };
    set_down(down_bits, vk, down);
    if let Some((generic, left, right)) = modifier_sides(vk) {
        let either = down_bits[left as usize] & 0x80 != 0 || down_bits[right as usize] & 0x80 != 0;
        set_down(down_bits, generic, either);
    }
    if down {
        recent[vk as usize] |= 1;
        if let Some((generic, _, _)) = modifier_sides(vk) {
            recent[generic as usize] |= 1;
        }
    }
}

pub unsafe extern "system" fn NtUserSendInput(
    count: u32,
    inputs: usize,
    size: i32,
    sent: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    if size as usize != size_of::<Input>() {
        return STATUS_INVALID_PARAMETER;
    }
    for index in 0..count as usize {
        // SAFETY: the caller's array of `count` records.
        let input = unsafe { (inputs as *const Input).add(index).read_unaligned() };
        INPUTS.with(|seen| seen.borrow_mut().push(input));
        if input.kind == INPUT_KEYBOARD
            && input.flags & (KEYEVENTF_SCANCODE | KEYEVENTF_UNICODE) == 0
        {
            if let Ok(vk) = u8::try_from(input.vk) {
                if vk != 0 {
                    let down = input.flags & KEYEVENTF_KEYUP == 0;
                    ASYNC.with(|state| async_press(&mut state.borrow_mut(), vk, down));
                }
            }
        }
    }
    // SAFETY: the caller's out-pointer.
    unsafe { sent.write(count) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserGetKeyState(vk: i32, state: *mut u32) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let byte = KEYS.with(|keys| keys.borrow().get(vk as usize).copied().unwrap_or(0));
    let answer = (if byte & 0x80 != 0 { 0xFF80 } else { 0 }) | u32::from(byte & 1);
    // SAFETY: the caller's out-pointer.
    unsafe { state.write(answer) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserGetAsyncKeyState(vk: i32, state: *mut u32) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let Ok(vk) = u8::try_from(vk) else {
        return STATUS_INVALID_PARAMETER;
    };
    let answer = ASYNC.with(|async_state| {
        let (down, recent) = &mut *async_state.borrow_mut();
        let recent_bit = recent[vk as usize] & 1;
        recent[vk as usize] = 0;
        (if down[vk as usize] & 0x80 != 0 {
            0x8000
        } else {
            0
        }) | u32::from(recent_bit)
    });
    // SAFETY: the caller's out-pointer.
    unsafe { state.write(answer) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserGetKeyboardState(keys: usize) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    if keys == 0 {
        return STATUS_ACCESS_VIOLATION;
    }
    let state = KEYS.with(|state| *state.borrow());
    // SAFETY: the caller's 256 bytes.
    unsafe { core::ptr::copy_nonoverlapping(state.as_ptr(), keys as *mut u8, 256) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserSetKeyboardState(keys: usize) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    if keys == 0 {
        return STATUS_ACCESS_VIOLATION;
    }
    let mut state = [0u8; 256];
    // SAFETY: the caller's 256 bytes.
    unsafe { core::ptr::copy_nonoverlapping(keys as *const u8, state.as_mut_ptr(), 256) };
    KEYS.with(|keys| *keys.borrow_mut() = state);
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserTranslateMessage(
    msg: *const Msg,
    _flags: u32,
    translated: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    // SAFETY: the caller's MSG.
    let msg = unsafe { msg.read() };
    CHARACTERS.with(|seen| seen.borrow_mut().push(msg));
    // SAFETY: the caller's out-pointer.
    unsafe { translated.write(1) };
    STATUS_SUCCESS
}
