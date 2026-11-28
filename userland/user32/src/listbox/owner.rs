//! The messages a list box sends its owner: notifications and owner-draw.

use rtl::gdi::Rect;
use rtl::user::{WM_COMMAND, WM_COMPAREITEM};

use super::consts::ODT_LISTBOX;
use super::geometry::font_height;
use super::state::{load, State};
use crate::{message, window};

/// MEASUREITEMSTRUCT (winuser.h's), as WM_MEASUREITEM's lParam names it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct MeasureItemStruct {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    item_width: u32,
    item_height: u32,
    item_data: u32,
}

/// DRAWITEMSTRUCT (winuser.h's), as WM_DRAWITEM's lParam names it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct DrawItemStruct {
    pub(super) ctl_type: u32,
    pub(super) ctl_id: u32,
    pub(super) item_id: u32,
    pub(super) item_action: u32,
    pub(super) item_state: u32,
    pub(super) hwnd_item: u32,
    pub(super) hdc: u32,
    pub(super) rc_item: Rect,
    pub(super) item_data: u32,
}

/// DELETEITEMSTRUCT (winuser.h's), as WM_DELETEITEM's lParam names it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct DeleteItemStruct {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    hwnd_item: u32,
    item_data: u32,
}

/// COMPAREITEMSTRUCT (winuser.h's), as WM_COMPAREITEM's lParam names it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CompareItemStruct {
    ctl_type: u32,
    ctl_id: u32,
    hwnd_item: u32,
    item_id1: u32,
    item_data1: u32,
    item_id2: u32,
    item_data2: u32,
    locale: u32,
}

/// The messages the parent receives that rtl does not name.
const WM_MEASUREITEM: u32 = 0x002C;
const WM_DELETEITEM: u32 = 0x002D;

/// The list box's id: its window's (GWL_ID), the one its creation gave it once the window is gone.
pub(super) fn id_of(window: usize, s: &State) -> u32 {
    window::window_data(window).map_or(s.id, |data| data.id)
}

/// `message` with the structure `value` sent to the owner, wParam the id: its answer (0 for no
/// owner). The structure lives on the caller's frame for the send.
pub(super) fn to_owner<T>(window: usize, message: u32, value: &mut T) -> i32 {
    let Some(s) = load(window) else {
        return 0;
    };
    if s.owner == 0 {
        return 0;
    }
    message::send(
        s.owner,
        message,
        id_of(window, &s),
        value as *mut T as usize as i32,
    )
    .unwrap_or(0)
}

/// The notification `code` sent to the owner (WM_COMMAND: the id and the code, the handle).
pub(super) fn notify(window: usize, code: u32) {
    let Some(s) = load(window) else {
        return;
    };
    if s.owner == 0 {
        return;
    }
    let id = id_of(window, &s);
    let _ = message::send(
        s.owner,
        WM_COMMAND,
        code << 16 | (id & 0xFFFF),
        window as i32,
    );
}

/// The notification `code`, sent only by an LBS_NOTIFY list box.
pub(super) fn notify_if_asked(window: usize, code: u32) {
    if load(window).is_some_and(|s| s.notifies()) {
        notify(window, code);
    }
}

/// WM_DELETEITEM for the item `index` (its value `data`) sent to the owner.
pub(super) fn delete_item_message(window: usize, index: u32, data: usize) {
    let Some(s) = load(window) else {
        return;
    };
    let mut item = DeleteItemStruct {
        ctl_type: ODT_LISTBOX,
        ctl_id: id_of(window, &s),
        item_id: index,
        hwnd_item: window as u32,
        item_data: data as u32,
    };
    to_owner(window, WM_DELETEITEM, &mut item);
}

/// WM_MEASUREITEM for the item `index` (its value or string `data`; for LBS_OWNERDRAWFIXED all
/// items) sent to the owner: the height it answers.
pub(super) fn measure(window: usize, index: u32, data: usize) -> u32 {
    let Some(s) = load(window) else {
        return 0;
    };
    let width = window::client_rect(window).map_or(0, |client| client.right.max(0) as u32);
    let mut item = MeasureItemStruct {
        ctl_type: ODT_LISTBOX,
        ctl_id: id_of(window, &s),
        item_id: index,
        item_width: width,
        item_height: font_height(window, s.font),
        item_data: data as u32,
    };
    to_owner(window, WM_MEASUREITEM, &mut item);
    item.item_height
}

/// WM_COMPAREITEM of `a` (a new item's value) and `b` (the item `index`'s): the owner's order.
pub(super) fn compare_items(window: usize, a: usize, index: u32, b: usize) -> core::cmp::Ordering {
    let Some(s) = load(window) else {
        return core::cmp::Ordering::Equal;
    };
    let mut item = CompareItemStruct {
        ctl_type: ODT_LISTBOX,
        ctl_id: id_of(window, &s),
        hwnd_item: window as u32,
        item_id1: u32::MAX,
        item_data1: a as u32,
        item_id2: index,
        item_data2: b as u32,
        locale: s.locale,
    };
    to_owner(window, WM_COMPAREITEM, &mut item).cmp(&0)
}
