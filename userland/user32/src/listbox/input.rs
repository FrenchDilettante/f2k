//! The keys, the mouse and the scrolling.

use rtl::user::{
    VK_CONTROL,
    VK_DOWN,
    VK_END,
    VK_HOME,
    VK_LEFT,
    VK_RIGHT,
    VK_SHIFT,
    VK_SPACE,
    VK_UP,
    WM_CHARTOITEM,
    WM_VKEYTOITEM,
};

use super::consts::{
    LBN_DBLCLK,
    LBN_SELCHANGE,
    LBS_NOSEL,
    LBS_WANTKEYBOARDINPUT,
    LB_ERR,
    SB_BOTTOM,
    SB_LINEDOWN,
    SB_LINEUP,
    SB_PAGEDOWN,
    SB_PAGEUP,
    SB_THUMBPOSITION,
    SB_THUMBTRACK,
    SB_TOP,
    VK_NEXT,
    VK_PRIOR,
};
use super::content::find;
use super::draw::is_selected;
use super::geometry::{item_at, page, per_column, set_top};
use super::owner::notify_if_asked;
use super::selection::{move_caret, select_one, select_range};
use super::state::{load, store, Selection, CAPTURED, DOUBLE};
use crate::message;

/// Whether the key `vk` is down.
fn down(vk: u32) -> bool {
    crate::keyboard::get_key_state(vk as i32) < 0
}

/// The caret and selection taken to `target` as the keys or the mouse take them (`toggle`: Space,
/// or an LBS_MULTIPLESEL click; see the module notes); whether either changed.
fn go_to(window: usize, target: u32, toggle: bool) -> bool {
    let Some(s) = load(window) else {
        return false;
    };
    if s.count == 0 {
        return false;
    }
    let target = target.min(s.count - 1);
    if s.style & LBS_NOSEL != 0 {
        return move_caret(window, target, false);
    }
    match s.multiple() {
        Selection::Single => select_one(window, target as i32),
        Selection::Multiple => {
            let moved = move_caret(window, target, false);
            let toggled = toggle && {
                let on = !is_selected(&s, target);
                select_range(window, target, target, on)
            };
            moved || toggled
        }
        Selection::Extended => {
            let (shift, control) = (down(VK_SHIFT), down(VK_CONTROL));
            let moved = move_caret(window, target, false);
            let Some(mut s) = load(window) else {
                return moved;
            };
            if control && !shift {
                if toggle {
                    let on = !is_selected(&s, target);
                    s.anchor = target as i32;
                    store(window, &s);
                    return select_range(window, target, target, on) || moved;
                }
                return moved;
            }
            let anchor = if shift && s.anchor >= 0 {
                s.anchor as u32
            } else {
                s.anchor = target as i32;
                store(window, &s);
                target
            };
            let (low, high) = (anchor.min(target), anchor.max(target));
            let mut changed = false;
            if !control {
                if low > 0 {
                    changed |= select_range(window, 0, low - 1, false);
                }
                if high + 1 < s.count {
                    changed |= select_range(window, high + 1, s.count - 1, false);
                }
            }
            changed |= select_range(window, low, high, true);
            changed || moved
        }
    }
}

/// WM_KEYDOWN: the keys of the module notes; LBN_SELCHANGE after a change.
pub(super) fn key(window: usize, vk: u32) {
    let Some(s) = load(window) else {
        return;
    };
    let mut vk = vk;
    let mut target = None;
    if s.style & LBS_WANTKEYBOARDINPUT != 0 {
        let caret = (s.caret.max(0) as u32) & 0xFFFF;
        let answer = s.owner != 0;
        if answer {
            match message::send(s.owner, WM_VKEYTOITEM, caret << 16 | vk, window as i32)
                .unwrap_or(-1)
            {
                -2 => return,
                -1 => {}
                index => {
                    target = Some(index as u32);
                    vk = 0;
                }
            }
        }
    }
    let Some(s) = load(window) else {
        return;
    };
    if s.count == 0 {
        return;
    }
    let caret = s.caret.clamp(0, s.count as i32 - 1) as u32;
    let last = s.count - 1;
    let shown = page(window, &s);
    let rows = if s.multicolumn() {
        per_column(window, &s)
    } else {
        1
    };
    // A single-selection list box with nothing selected takes the caret's item first.
    let fresh = s.single() && s.selection < 0;
    let toggle = vk == VK_SPACE;
    let target = match (target, vk) {
        (Some(target), _) => target,
        (None, VK_UP) | (None, VK_DOWN) if fresh => caret,
        (None, VK_LEFT) | (None, VK_RIGHT) if fresh && rows == 1 => caret,
        (None, VK_UP) => caret.saturating_sub(1),
        (None, VK_DOWN) => (caret + 1).min(last),
        (None, VK_LEFT) => caret.saturating_sub(rows),
        (None, VK_RIGHT) => (caret + rows).min(last),
        (None, VK_PRIOR) => caret.saturating_sub(shown.saturating_sub(1).max(1)),
        (None, VK_NEXT) => (caret + shown.saturating_sub(1).max(1)).min(last),
        (None, VK_HOME) => 0,
        (None, VK_END) => last,
        (None, VK_SPACE) => {
            if s.multiple() == Selection::Single {
                return;
            }
            caret
        }
        _ => return,
    };
    if go_to(window, target, toggle) {
        notify_if_asked(window, LBN_SELCHANGE);
    }
}

/// WM_CHAR: the next item whose text starts with the character, round the end
/// (LBS_WANTKEYBOARDINPUT: WM_CHARTOITEM first); LBN_SELCHANGE after a change.
pub(super) fn typed(window: usize, unit: u16) {
    let Some(s) = load(window) else {
        return;
    };
    let mut target = None;
    if s.style & LBS_WANTKEYBOARDINPUT != 0 && s.owner != 0 {
        let caret = (s.caret.max(0) as u32) & 0xFFFF;
        match message::send(
            s.owner,
            WM_CHARTOITEM,
            caret << 16 | u32::from(unit),
            window as i32,
        )
        .unwrap_or(-1)
        {
            -2 => return,
            -1 => {}
            index => target = Some(index as u32),
        }
    }
    let Some(s) = load(window) else {
        return;
    };
    let target = match target {
        Some(target) => target,
        None => {
            if unit < 0x20 || !s.has_strings() {
                return;
            }
            match find(window, s.caret, &[unit], 0, false) {
                LB_ERR => return,
                found => found as u32,
            }
        }
    };
    if go_to(window, target, false) {
        notify_if_asked(window, LBN_SELCHANGE);
    }
}

/// A press (`double`: a double click's) at the client point (`x`, `y`): the focus and the capture
/// taken, the item under it selected (LBN_SELCHANGE on a change), LBN_DBLCLK for `double`.
pub(super) fn press(window: usize, x: i32, y: i32, double: bool) {
    if crate::focus::get_focus() != window {
        crate::focus::set_focus(window);
    }
    let Some(mut s) = load(window) else {
        return;
    };
    s.flags |= CAPTURED;
    if double {
        s.flags |= DOUBLE;
    } else {
        s.flags &= !DOUBLE;
    }
    store(window, &s);
    crate::mouse::set_capture(window);
    let Some(s) = load(window) else {
        return;
    };
    if s.count == 0 {
        return;
    }
    let (index, _) = item_at(window, &s, x, y);
    let toggle = s.multiple() == Selection::Multiple || (down(VK_CONTROL) && !double);
    if go_to(window, index, toggle && !double) {
        notify_if_asked(window, LBN_SELCHANGE);
    }
    if double {
        notify_if_asked(window, LBN_DBLCLK);
    }
}

/// A move under the capture: the selection follows (single-selection and LBS_EXTENDEDSEL).
pub(super) fn drag(window: usize, x: i32, y: i32) {
    let Some(s) = load(window) else {
        return;
    };
    if s.flags & CAPTURED == 0 || s.count == 0 || s.multiple() == Selection::Multiple {
        return;
    }
    let (index, _) = item_at(window, &s, x, y);
    if index as i32 == s.caret && (!s.single() || s.selection == index as i32) {
        return;
    }
    let changed = if s.single() {
        go_to(window, index, false)
    } else {
        // An extended selection's drag reaches from the anchor, as Shift does.
        let anchor = s.anchor.max(0) as u32;
        let moved = move_caret(window, index, false);
        let (low, high) = (anchor.min(index), anchor.max(index));
        let mut changed = moved;
        if low > 0 {
            changed |= select_range(window, 0, low - 1, false);
        }
        if high + 1 < s.count {
            changed |= select_range(window, high + 1, s.count - 1, false);
        }
        changed | select_range(window, low, high, true)
    };
    if changed {
        notify_if_asked(window, LBN_SELCHANGE);
    }
}

/// The press's end: the capture let go.
pub(super) fn release(window: usize) {
    let Some(mut s) = load(window) else {
        return;
    };
    if s.flags & CAPTURED == 0 {
        return;
    }
    s.flags &= !(CAPTURED | DOUBLE);
    store(window, &s);
    crate::mouse::release_capture();
}

/// WM_VSCROLL (WM_HSCROLL for an LBS_MULTICOLUMN list box, by columns): the top index moved.
pub(super) fn scroll(window: usize, request: u32, position: u32) {
    let Some(s) = load(window) else {
        return;
    };
    let step = if s.multicolumn() {
        per_column(window, &s)
    } else {
        1
    };
    let shown = page(window, &s);
    let top = s.top;
    let target = match request {
        SB_LINEUP => top.saturating_sub(step),
        SB_LINEDOWN => top + step,
        SB_PAGEUP => top.saturating_sub(shown.max(step)),
        SB_PAGEDOWN => top + shown.max(step),
        SB_THUMBPOSITION | SB_THUMBTRACK => position * step,
        SB_TOP => 0,
        SB_BOTTOM => s.count,
        _ => return,
    };
    set_top(window, target);
}
