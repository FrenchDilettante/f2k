//! The dialog's controls: the tab and group walks, and the dialog manager's focus.

use rtl::user::*;

use super::state::{read_word, write_long, DEFAULT_ID, FLAGS, FOCUS_SAVE, HAS_DEFAULT};
use super::*;
use crate::records::WindowList;
use crate::{focus, message, window};

/// Whether `window` is `ancestor` or below it, up its chain of parents; the last error untouched.
pub fn is_descendant(ancestor: usize, window: usize) -> bool {
    let mut current = window;
    for _ in 0..64 {
        if current == 0 {
            return false;
        }
        if current == ancestor {
            return true;
        }
        let Some(style) = window::style_of(current) else {
            return false;
        };
        if style & WS_CHILD == 0 {
            return false;
        }
        current = window::links(current).map_or(0, |links| links.parent as usize);
    }
    false
}

/// The control's WM_GETDLGCODE answer (`msg` the address of the MSG asked about, 0 for none).
pub fn dialog_code(control: usize, msg: usize) -> u32 {
    message::send(control, WM_GETDLGCODE, 0, msg as i32).unwrap_or(0) as u32
}

/// The dialog's child with the id `id`, 0 for none; the last error untouched.
pub fn child_by_id(dialog: usize, id: u32) -> usize {
    window::children(dialog)
        .find(|&child| window::window_data(child).is_ok_and(|data| data.id == id))
        .unwrap_or(0)
}

/// How deep the walks descend into control parents inside control parents.
const MOST_NESTING: usize = 8;

/// Whether the walks descend into `window`: a visible, enabled WS_EX_CONTROLPARENT window (a
/// DS_CONTROL child dialog), whose controls stand in its place among its siblings.
fn control_parent(window: usize) -> bool {
    window::window_info(window).is_ok_and(|info| {
        info.ex_style & WS_EX_CONTROLPARENT != 0
            && info.style & (WS_VISIBLE | WS_DISABLED) == WS_VISIBLE
    })
}

/// The controls below `parent`, from the top of the z-order, as many as there are. A control
/// parent among them gives its own controls in its place, depth first.
pub(super) fn control_list(parent: usize) -> WindowList {
    fn gather(parent: usize, out: &mut WindowList, depth: usize) {
        for child in window::children(parent) {
            if depth < MOST_NESTING && control_parent(child) {
                gather(child, out, depth + 1);
            } else if !out.push(child) {
                return;
            }
        }
    }
    let mut controls = WindowList::new();
    gather(parent, &mut controls, 0);
    controls
}

/// The window's direct children, from the top of the z-order, as many as there are.
fn child_list(parent: usize) -> WindowList {
    let mut children = WindowList::new();
    for child in window::children(parent) {
        if !children.push(child) {
            break;
        }
    }
    children
}

/// Whether a control may take the focus: its style visible, enabled and, for `tab`, a tab stop.
pub(super) fn takes_focus(control: usize, tab: bool) -> bool {
    let wanted = WS_VISIBLE | if tab { WS_TABSTOP } else { 0 };
    window::style_of(control).is_some_and(|style| style & (wanted | WS_DISABLED) == wanted)
}

/// GetNextDlgTabItem's walk: the control after `from` (before it with `previous`) in the dialog's
/// z-order that is a visible, enabled tab stop, round the end; the first one from the top (the
/// last with `previous`) for no `from`; `from` itself when no other is one, 0 when no control is.
/// The walk descends into control parents (see [`control_list`]).
pub fn next_tab_item(dialog: usize, from: usize, previous: bool) -> usize {
    let controls = control_list(dialog);
    let controls = controls.as_slice();
    let count = controls.len();
    if count == 0 {
        return 0;
    }
    let start = controls.iter().position(|&control| control == from);
    for step in 1..=count {
        let index = match (start, previous) {
            (Some(at), false) => (at + step) % count,
            (Some(at), true) => (at + count - step % count) % count,
            (None, false) => step - 1,
            (None, true) => count - step,
        };
        if takes_focus(controls[index], true) {
            return controls[index];
        }
    }
    if start.is_some() {
        from
    } else {
        0
    }
}

/// The group around `children[at]`: from the child with WS_GROUP at or before it to the next one
/// with WS_GROUP, that one excluded, as a range of indices.
fn group_range(children: &[usize], at: usize) -> core::ops::Range<usize> {
    let group = |child: usize| window::style_of(child).is_some_and(|style| style & WS_GROUP != 0);
    let first = (0..=at)
        .rev()
        .find(|&index| group(children[index]))
        .unwrap_or(0);
    let end = (at + 1..children.len())
        .find(|&index| group(children[index]))
        .unwrap_or(children.len());
    first..end
}

/// GetNextDlgGroupItem's walk: within `from`'s group among its siblings (its parent the dialog or
/// a control parent inside it), the visible, enabled control after it (before it with
/// `previous`), round the group's end; a control parent in the group gives its first such control
/// (its last with `previous`). `from` itself when there is no other.
pub fn next_group_item(dialog: usize, from: usize, previous: bool) -> usize {
    let parent = window::links(from).map_or(0, |links| links.parent as usize);
    if parent == 0 || !is_descendant(dialog, parent) {
        return from;
    }
    let children = child_list(parent);
    let children = children.as_slice();
    let Some(at) = children.iter().position(|&child| child == from) else {
        return from;
    };
    let range = group_range(children, at);
    let size = range.len();
    let offset = at - range.start;
    for step in 1..size {
        let child = children[range.start
            + if previous {
                (offset + size - step) % size
            } else {
                (offset + step) % size
            }];
        let control = if control_parent(child) {
            let inner = control_list(child);
            let mut candidates = inner.as_slice().iter().copied();
            let found = if previous {
                candidates.rfind(|&control| takes_focus(control, false))
            } else {
                candidates.find(|&control| takes_focus(control, false))
            };
            found.unwrap_or(0)
        } else if takes_focus(child, false) {
            child
        } else {
            0
        };
        if control != 0 {
            return control;
        }
    }
    from
}

/// The control after `from` in its group, round the group's end, whatever its state (an automatic
/// radio button's walk over the buttons it unchecks); `from` itself when it is alone.
pub fn next_group_item_any(parent: usize, from: usize) -> usize {
    let children = child_list(parent);
    let children = children.as_slice();
    let Some(at) = children.iter().position(|&child| child == from) else {
        return from;
    };
    let range = group_range(children, at);
    let next = if at + 1 < range.end {
        at + 1
    } else {
        range.start
    };
    children[next]
}

use core::sync::atomic::{AtomicBool, Ordering};

/// The focus is being moved by the keyboard (Tab or an arrow in IsDialogMessage): a radio button
/// the keyboard reaches unchecked is clicked, where the dialog's initial focus is not. Set around
/// the one focus set, read in the button's WM_SETFOCUS, which that set sends synchronously.
pub(crate) static FOCUS_BY_KEYBOARD: AtomicBool = AtomicBool::new(false);

/// Whether the focus is being moved by the keyboard right now.
pub(crate) fn focus_by_keyboard() -> bool {
    FOCUS_BY_KEYBOARD.load(Ordering::Acquire)
}

/// The focus moved to `control` by the dialog manager (DlgSetFocus): a DLGC_HASSETSEL control (an
/// edit) has all its text selected first, as Windows 2000's does, then the focus set, the control
/// kept for the next activation, and the default push button's look moved with it.
pub fn set_dialog_focus(dialog: usize, control: usize) {
    if dialog_code(control, 0) & DLGC_HASSETSEL != 0 {
        let _ = message::send(control, crate::edit::EM_SETSEL, 0, -1);
    }
    focus::set_focus(control);
    if focus::get_focus() == control {
        write_long(dialog, FOCUS_SAVE, control as u32);
    }
    check_default_button(dialog, control);
}

/// The default push button's look where the focus is: a push button with the focus looks the
/// default (Enter presses it), and otherwise the dialog's default button does; every other push
/// button looks a plain one. DM_GETDEFID's id does not change.
pub(super) fn check_default_button(dialog: usize, focus: usize) {
    let push = |control: usize| {
        control != 0 && dialog_code(control, 0) & (DLGC_DEFPUSHBUTTON | DLGC_UNDEFPUSHBUTTON) != 0
    };
    let target = if push(focus) {
        focus
    } else if read_word(dialog, FLAGS) & HAS_DEFAULT != 0 {
        let default = child_by_id(dialog, u32::from(read_word(dialog, DEFAULT_ID)));
        if push(default) {
            default
        } else {
            0
        }
    } else {
        0
    };
    for child in window::children(dialog) {
        let code = dialog_code(child, 0);
        if child == target && code & DLGC_UNDEFPUSHBUTTON != 0 {
            let _ = message::send(child, BM_SETSTYLE, BS_DEFPUSHBUTTON, 1);
        } else if child != target && code & DLGC_DEFPUSHBUTTON != 0 {
            let _ = message::send(child, BM_SETSTYLE, BS_PUSHBUTTON, 1);
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::dialog::keyboard::get_dlg_ctrl_id_quiet;
    use crate::dialog::testkit::*;

    /// Tab walks into a DS_CONTROL child dialog's controls in its place in the z-order, and out
    /// of it again, round the end both ways.
    #[test]
    fn tab_walks_through_a_nested_control_parent() {
        let (outer, inner) = nested_dialogs();
        let id = |control: usize| get_dlg_ctrl_id_quiet(control);
        let ok = child_by_id(outer, 1);
        let alpha = child_by_id(inner, 201);
        assert_ne!(alpha, 0);
        let mut forward = std::vec::Vec::new();
        let mut at = ok;
        for _ in 0..4 {
            at = next_tab_item(outer, at, false);
            forward.push(id(at));
        }
        assert_eq!(forward, [3, 201, 202, 1]);
        let mut back = std::vec::Vec::new();
        for _ in 0..4 {
            at = next_tab_item(outer, at, true);
            back.push(id(at));
        }
        assert_eq!(back, [202, 201, 3, 1]);
        assert_eq!(next_tab_item(outer, 0, false), ok);
    }

    /// The arrows' walk stays in the nested dialog's group, round its end both ways.
    #[test]
    fn arrows_walk_a_nested_control_parents_group() {
        let (outer, inner) = nested_dialogs();
        let alpha = child_by_id(inner, 201);
        let beta = child_by_id(inner, 202);
        assert_eq!(next_group_item(outer, alpha, false), beta);
        assert_eq!(next_group_item(outer, beta, false), alpha);
        assert_eq!(next_group_item(outer, alpha, true), beta);
    }

    /// Tab and the arrows reach every control of a dialog with more than the walks' old limit
    /// (256): the 300th follows the 299th, and the first follows the 300th round the end.
    #[test]
    fn the_walks_reach_past_a_fixed_number_of_controls() {
        let (dialog, controls) = crowded_dialog(300, WS_TABSTOP);
        assert_eq!(next_tab_item(dialog, controls[298], false), controls[299]);
        assert_eq!(next_tab_item(dialog, controls[299], false), controls[0]);
        assert_eq!(next_tab_item(dialog, controls[0], true), controls[299]);
        assert_eq!(next_tab_item(dialog, 0, true), controls[299]);
        assert_eq!(next_group_item(dialog, controls[298], false), controls[299]);
        assert_eq!(next_group_item(dialog, controls[299], false), controls[0]);
        assert_eq!(next_group_item(dialog, controls[0], true), controls[299]);
        assert_eq!(next_group_item_any(dialog, controls[299]), controls[0]);
        window::destroy_window(dialog);
    }
}
