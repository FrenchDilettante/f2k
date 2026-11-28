//! The selection and the caret.

use rtl::edge::OutBuf;

use super::consts::{ODA_FOCUS, ODA_SELECT};
use super::draw::{draw_marks, is_selected, Marks};
use super::geometry::show_item;
use super::items::{item, put_item};
use super::state::{load, store, State};

/// A single-selection list box's selection (and caret) moved to `index` (-1: none), both items
/// drawn (ODA_SELECT), the list scrolled to show it; whether it changed.
pub(super) fn select_one(window: usize, index: i32) -> bool {
    let Some(mut s) = load(window) else {
        return false;
    };
    let old = s.selection;
    let old_caret = s.caret;
    if old == index && (index < 0 || old_caret == index) {
        return false;
    }
    s.selection = index;
    if index >= 0 {
        s.caret = index;
    }
    store(window, &s);
    let mut marks = Marks::new();
    if s.focused() && old_caret != s.caret {
        marks.add(old_caret, ODA_FOCUS);
    }
    if old != index {
        marks.add(old, ODA_SELECT);
        marks.add(index, ODA_SELECT);
    }
    if s.focused() && old_caret != s.caret {
        marks.add(s.caret, ODA_FOCUS);
    }
    draw_marks(window, &marks);
    if index >= 0 {
        show_item(window, index as u32);
    }
    old != index
}

/// A multiple-selection list box's items `from` to `to` (inclusive) set to `on`, the changed ones
/// drawn; whether any changed.
pub(super) fn select_range(window: usize, from: u32, to: u32, on: bool) -> bool {
    let Some(s) = load(window) else {
        return false;
    };
    if s.count == 0 {
        return false;
    }
    let to = to.min(s.count - 1);
    let mut marks = Marks::new();
    let mut changed = false;
    for index in from..=to {
        if let Some(mut value) = item(&s, index) {
            if (value.selected != 0) != on {
                value.selected = on as u32;
                put_item(&s, index, value);
                marks.add(index as i32, ODA_SELECT);
                changed = true;
            }
        }
    }
    draw_marks(window, &marks);
    changed
}

/// The caret moved to `index` (both items redrawn while focused), the list scrolled to show it
/// unless `partial`; whether it moved.
pub(super) fn move_caret(window: usize, index: u32, partial: bool) -> bool {
    let Some(mut s) = load(window) else {
        return false;
    };
    let old = s.caret;
    if old == index as i32 {
        if !partial {
            show_item(window, index);
        }
        return false;
    }
    s.caret = index as i32;
    store(window, &s);
    if s.focused() {
        let mut marks = Marks::new();
        marks.add(old, ODA_FOCUS);
        marks.add(index as i32, ODA_FOCUS);
        draw_marks(window, &marks);
    }
    if !partial {
        show_item(window, index);
    }
    true
}

/// The selected items' indices into the caller's array at `buffer` (at most `room`): how many.
pub(super) fn selected_items(s: &State, room: u32, buffer: i32) -> i32 {
    if buffer == 0 {
        return 0;
    }
    let wanted = (0..s.count)
        .filter(|&index| is_selected(s, index))
        .take(room as usize);
    let count = wanted.clone().count();
    // SAFETY: LB_GETSELITEMS' lParam as its sender hands it over: an array of wParam integers.
    let mut out = unsafe { OutBuf::new(buffer as usize as *mut i32, count) };
    for (slot, index) in wanted.enumerate() {
        out.set(slot, index as i32);
    }
    count as i32
}
