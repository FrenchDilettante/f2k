//! The stand-ins' menus, and the handle tags of their menus, tables and icons.

use std::cell::RefCell;
use std::vec::Vec;

use rtl::status::*;
use rtl::user::*;

use super::*;

/// The high words of the stand-ins' menu, table and icon handles (the kernel's tags).
pub const HOST_MENU_TAG: u32 = 0x0003_0000;
pub const HOST_TABLE_TAG: u32 = 0x0004_0000;
pub const HOST_CURSOR_TAG: u32 = 0x0005_0000;

/// An item of one of the stand-ins' menus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostItem {
    pub item_type: u32,
    pub state: u32,
    pub id: u32,
    pub submenu: u32,
    pub item_data: u32,
    pub checked: u32,
    pub unchecked: u32,
    pub bitmap: u32,
    pub text: Vec<u16>,
}

/// One of the stand-ins' menus: its items, or none once destroyed.
#[derive(Clone, Debug, Default)]
pub struct HostMenu {
    pub popup: bool,
    pub items: Option<Vec<HostItem>>,
}

std::thread_local! {
    /// The menus, by handle (index + 1, tagged); the windows' menus.
    pub static MENUS: RefCell<Vec<HostMenu>> = const { RefCell::new(Vec::new()) };
    pub static WINDOW_MENUS: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
    /// The windows' copies of the system menu (NtUserGetSystemMenu's).
    pub static SYSTEM_MENUS: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
}

fn menu_index(handle: usize) -> Result<usize, u32> {
    let handle = handle as u32;
    if handle & 0xFFFF_0000 != HOST_MENU_TAG {
        return Err(INVALID_MENU_HANDLE);
    }
    let index = (handle & 0xFFFF) as usize;
    MENUS.with(|menus| match menus.borrow().get(index.wrapping_sub(1)) {
        Some(menu) if menu.items.is_some() => Ok(index - 1),
        _ => Err(INVALID_MENU_HANDLE),
    })
}

/// The item `item` names in the menu at `index`: the menu holding it and its position.
fn find_item(menus: &[HostMenu], index: usize, item: u32, flags: u32) -> Option<(usize, usize)> {
    let items = menus[index].items.as_ref()?;
    if flags & rtl::menu::MF_BYPOSITION != 0 {
        return ((item as usize) < items.len()).then_some((index, item as usize));
    }
    for (position, entry) in items.iter().enumerate() {
        if entry.id == item {
            return Some((index, position));
        }
        if entry.submenu != 0 {
            let sub = (entry.submenu & 0xFFFF) as usize - 1;
            if let Some(found) = find_item(menus, sub, item, 0) {
                return Some(found);
            }
        }
    }
    None
}

pub unsafe extern "system" fn FindResourceExA(
    module: usize,
    kind: *const u8,
    name: *const u8,
    language: u32,
) -> usize {
    // SAFETY: the stand-in serves numbers, which FindResourceExW's takes the same.
    unsafe { FindResourceExW(module, kind as *const u16, name as *const u16, language) }
}

pub unsafe extern "system" fn NtUserCallNoParam(routine: u32, result: *mut u32) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    let handle = match routine {
        NO_PARAM_CREATE_MENU | NO_PARAM_CREATE_POPUP_MENU => MENUS.with(|menus| {
            let mut menus = menus.borrow_mut();
            menus.push(HostMenu {
                popup: routine == NO_PARAM_CREATE_POPUP_MENU,
                items: Some(Vec::new()),
            });
            menus.len() as u32 | HOST_MENU_TAG
        }),
        NO_PARAM_CREATE_EMPTY_CURSOR => CURSORS.with(|cursors| {
            let mut cursors = cursors.borrow_mut();
            cursors.push(rtl::icon::CursorData::default());
            cursors.len() as u32 | HOST_CURSOR_TAG
        }),
        NO_PARAM_DESTROY_CARET => {
            let caret = CARET.with(|caret| caret.get());
            if caret.window == 0 {
                return STATUS_ACCESS_DENIED;
            }
            CARET.with(|cell| {
                cell.set(HostCaret {
                    x: caret.x,
                    y: caret.y,
                    ..HostCaret::default()
                })
            });
            1
        }
        NO_PARAM_RELEASE_CAPTURE => {
            let mut previous = 0;
            // SAFETY: a local out-pointer.
            unsafe { NtUserSetCapture(0, &mut previous) };
            1
        }
        _ => return STATUS_INVALID_PARAMETER,
    };
    // SAFETY: the caller's out-pointer.
    unsafe { result.write(handle) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserThunkedMenuItemInfo(
    menu: usize,
    item: u32,
    flags: u32,
    operation: u32,
    info: *mut u8,
    text: *const u16,
) -> u32 {
    use rtl::menu::*;
    SERVICES.with(|count| count.set(count.get() + 1));
    let index = match menu_index(menu) {
        Ok(index) => index,
        Err(status) => return status,
    };
    MENUS.with(|menus| {
        let mut menus = menus.borrow_mut();
        match operation {
            MENU_ITEM_INSERT | MENU_ITEM_SET => {
                // SAFETY: the caller's MENUITEMINFOW, and the text it names.
                let given = unsafe { (info as *const MenuItemInfoW).read_unaligned() };
                let text = if text.is_null() {
                    Vec::new()
                } else {
                    // SAFETY: as above.
                    unsafe { core::slice::from_raw_parts(text, given.cch as usize) }.to_vec()
                };
                let found = find_item(&menus, index, item, flags);
                let (holder, position) = if operation == MENU_ITEM_INSERT {
                    let count = menus[index].items.as_ref().unwrap().len();
                    match (flags & MF_BYPOSITION != 0, found) {
                        (true, _) => (index, (item as usize).min(count)),
                        (false, Some(found)) => found,
                        (false, None) => (index, count),
                    }
                } else {
                    match found {
                        Some(found) => found,
                        None => return MENU_ITEM_NOT_FOUND,
                    }
                };
                let items = menus[holder].items.as_mut().unwrap();
                if operation == MENU_ITEM_INSERT {
                    items.insert(position, HostItem::default());
                }
                let entry = &mut items[position];
                let mask = given.mask;
                if mask & (MIIM_FTYPE | MIIM_TYPE) != 0 {
                    entry.item_type = given.item_type;
                }
                if mask & MIIM_STATE != 0 {
                    entry.state = given.state | entry.state & (MFS_DEFAULT | MFS_HILITE);
                }
                if mask & MIIM_ID != 0 {
                    entry.id = given.id;
                }
                if mask & MIIM_SUBMENU != 0 {
                    entry.submenu = given.submenu;
                }
                if mask & MIIM_DATA != 0 {
                    entry.item_data = given.item_data;
                }
                if mask & MIIM_CHECKMARKS != 0 {
                    entry.checked = given.checked;
                    entry.unchecked = given.unchecked;
                }
                if mask & MIIM_BITMAP != 0 {
                    entry.bitmap = given.bitmap;
                }
                if mask & (MIIM_STRING | MIIM_TYPE) != 0 {
                    entry.text = text;
                }
                if operation == MENU_ITEM_INSERT && entry.item_type & MFT_SEPARATOR != 0 {
                    entry.state |= MFS_GRAYED;
                }
                STATUS_SUCCESS
            }
            MENU_ITEM_QUERY | MENU_QUERY => {
                let mut answer = MenuItemAnswer::EMPTY;
                if operation == MENU_QUERY {
                    answer.count = menus[index].items.as_ref().unwrap().len() as u32;
                } else {
                    let Some((holder, position)) = find_item(&menus, index, item, flags) else {
                        return MENU_ITEM_NOT_FOUND;
                    };
                    let items = menus[holder].items.as_ref().unwrap();
                    let entry = &items[position];
                    answer.count = items.len() as u32;
                    answer.holder = (holder as u32 + 1) | HOST_MENU_TAG;
                    answer.position = position as u32;
                    answer.item_type = entry.item_type;
                    answer.state = entry.state;
                    answer.id = entry.id;
                    answer.item_data = entry.item_data;
                    answer.checked = entry.checked;
                    answer.unchecked = entry.unchecked;
                    answer.bitmap = entry.bitmap;
                    answer.submenu = entry.submenu;
                    if entry.submenu != 0 {
                        let sub = (entry.submenu & 0xFFFF) as usize - 1;
                        answer.submenu_count =
                            menus[sub].items.as_ref().map_or(0, |i| i.len() as u32);
                    }
                    answer.text_length = entry.text.len() as u32;
                    answer.text[..entry.text.len()].copy_from_slice(&entry.text);
                }
                // SAFETY: the caller's answer.
                unsafe { (info as *mut MenuItemAnswer).write_unaligned(answer) };
                STATUS_SUCCESS
            }
            _ => STATUS_INVALID_PARAMETER,
        }
    })
}

pub unsafe extern "system" fn NtUserDestroyMenu(menu: usize) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    match menu_index(menu) {
        Ok(index) => {
            MENUS.with(|menus| menus.borrow_mut()[index].items = None);
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// RemoveMenu's and DeleteMenu's removal: the item taken out, the popup it opened destroyed for
/// `delete`.
fn remove_item(menu: usize, item: u32, flags: u32, delete: bool) -> u32 {
    on_item(menu, item, flags, |menus, holder, position| {
        let entry = menus[holder].items.as_mut().unwrap().remove(position);
        if delete && entry.submenu != 0 {
            menus[(entry.submenu & 0xFFFF) as usize - 1].items = None;
        }
    })
}

/// One item's service, counted: `act` on the menus and the item's holder and position.
fn on_item(
    menu: usize,
    item: u32,
    flags: u32,
    act: impl FnOnce(&mut [HostMenu], usize, usize),
) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    let done = menu_index(menu).and_then(|index| {
        MENUS.with(|menus| {
            let mut menus = menus.borrow_mut();
            let (holder, position) =
                find_item(&menus, index, item, flags).ok_or(MENU_ITEM_NOT_FOUND)?;
            act(&mut menus, holder, position);
            Ok(())
        })
    });
    done.err().unwrap_or(STATUS_SUCCESS)
}

pub unsafe extern "system" fn NtUserRemoveMenu(menu: usize, item: u32, flags: u32) -> u32 {
    remove_item(menu, item, flags, false)
}

pub unsafe extern "system" fn NtUserDeleteMenu(menu: usize, item: u32, flags: u32) -> u32 {
    remove_item(menu, item, flags, true)
}

pub unsafe extern "system" fn NtUserSetMenuDefaultItem(
    menu: usize,
    item: u32,
    by_position: u32,
) -> u32 {
    use rtl::menu::{MFS_DEFAULT, MFT_SEPARATOR};
    SERVICES.with(|count| count.set(count.get() + 1));
    let index = match menu_index(menu) {
        Ok(index) => index,
        Err(status) => return status,
    };
    MENUS.with(|menus| {
        let mut menus = menus.borrow_mut();
        let items = menus[index].items.as_mut().unwrap();
        let target = if item == u32::MAX {
            None
        } else {
            let position = if by_position != 0 {
                ((item as usize) < items.len()).then_some(item as usize)
            } else {
                items.iter().position(|entry| entry.id == item)
            };
            match position {
                Some(p) if items[p].item_type & MFT_SEPARATOR == 0 => Some(p),
                _ => return MENU_ITEM_NOT_FOUND,
            }
        };
        for (position, entry) in items.iter_mut().enumerate() {
            entry.state &= !MFS_DEFAULT;
            if Some(position) == target {
                entry.state |= MFS_DEFAULT;
            }
        }
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserGetSystemMenu(
    window: usize,
    revert: u32,
    made: usize,
    answer: *mut u32,
) -> u32 {
    if let Err(status) = wm(|wm| wm.window(window).map(|_| ())) {
        return status;
    }
    let copy = SYSTEM_MENUS.with(|menus| {
        menus
            .borrow()
            .iter()
            .find(|&&(w, m)| w == window && menu_index(m).is_ok())
            .map(|&(_, m)| m)
    });
    let menu = match (revert != 0, copy) {
        (true, copy) => {
            if let Some(copy) = copy {
                let index = menu_index(copy).unwrap();
                MENUS.with(|menus| menus.borrow_mut()[index].items = None);
            }
            0
        }
        (false, Some(copy)) => copy,
        (false, None) if made != 0 => {
            SYSTEM_MENUS.with(|menus| menus.borrow_mut().push((window, made)));
            made
        }
        (false, None) => 0,
    };
    // SAFETY: the caller's out-pointer.
    unsafe { answer.write(menu as u32) };
    STATUS_SUCCESS
}

/// CheckMenuItem's and EnableMenuItem's change: `bits` of the item's state set to `value`'s.
fn change_state(menu: usize, item: u32, flags: u32, bits: u32, previous: *mut u32) -> u32 {
    on_item(menu, item, flags, |menus, holder, position| {
        let entry = &mut menus[holder].items.as_mut().unwrap()[position];
        // SAFETY: the caller's out-pointer.
        unsafe { previous.write(entry.state & bits) };
        entry.state = entry.state & !bits | flags & bits;
    })
}

pub unsafe extern "system" fn NtUserCheckMenuItem(
    menu: usize,
    item: u32,
    check: u32,
    previous: *mut u32,
) -> u32 {
    change_state(menu, item, check, rtl::menu::MF_CHECKED, previous)
}

pub unsafe extern "system" fn NtUserEnableMenuItem(
    menu: usize,
    item: u32,
    enable: u32,
    previous: *mut u32,
) -> u32 {
    change_state(menu, item, enable, 3, previous)
}

pub unsafe extern "system" fn NtUserSetMenu(window: usize, menu: usize, _repaint: u32) -> u32 {
    if let Err(status) = wm(|wm| wm.window(window).map(|_| ())) {
        return status;
    }
    if menu != 0 {
        if let Err(status) = menu_index(menu) {
            return status;
        }
    }
    WINDOW_MENUS.with(|menus| {
        let mut menus = menus.borrow_mut();
        menus.retain(|&(w, _)| w != window);
        menus.push((window, menu));
    });
    STATUS_SUCCESS
}

/// The menu SetMenu gave the window (0 for none).
pub fn window_menu(window: usize) -> usize {
    WINDOW_MENUS.with(|menus| {
        menus
            .borrow()
            .iter()
            .find(|&&(w, _)| w == window)
            .map_or(0, |&(_, m)| m)
    })
}
