//! IsDialogMessage: the dialog's keyboard interface.

use rtl::edge::In;
use rtl::user::*;

use super::controls::{control_list, takes_focus, FOCUS_BY_KEYBOARD};
use super::*;
use crate::{focus, message, window};

/// IsDialogMessage's core, for a narrow (`ansi`) or wide message: one for a window outside the
/// dialog and its controls is left (FALSE). For the others, unless the key's control wants it
/// (WM_GETDLGCODE), Tab and Shift+Tab move the focus through the tab stops, the arrows through the
/// group, Enter presses the focused push button or the default one (WM_COMMAND to the dialog with
/// its id and handle; IDOK when there is none), Esc presses IDCANCEL, and a character presses the
/// control with that mnemonic; any other message is translated and dispatched. TRUE.
pub fn is_dialog_message(dialog: usize, msg: &Msg, ansi: bool) -> bool {
    let target = msg.hwnd as usize;
    if dialog == 0 || (target != dialog && !is_descendant(dialog, target)) {
        return false;
    }
    let handled = match msg.message {
        WM_KEYDOWN => key_down(dialog, msg),
        WM_CHAR | WM_SYSCHAR => character(dialog, msg, ansi),
        _ => false,
    };
    if !handled {
        message::translate(msg);
        message::dispatch(msg, ansi);
    }
    true
}

/// IsDialogMessage's WM_KEYDOWN: whether the dialog handled the key.
fn key_down(dialog: usize, msg: &Msg) -> bool {
    let code = dialog_code(msg.hwnd as usize, msg as *const Msg as usize);
    if code & (DLGC_WANTALLKEYS | DLGC_WANTMESSAGE) != 0 {
        return false;
    }
    let focus = focus::get_focus();
    match msg.wparam {
        VK_TAB if code & DLGC_WANTTAB == 0 => {
            let back = crate::keyboard::get_key_state(VK_SHIFT as i32) < 0;
            let next = next_tab_item(dialog, focus, back);
            if next != 0 {
                FOCUS_BY_KEYBOARD.store(true, core::sync::atomic::Ordering::Release);
                set_dialog_focus(dialog, next);
                FOCUS_BY_KEYBOARD.store(false, core::sync::atomic::Ordering::Release);
            }
            true
        }
        VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN if code & DLGC_WANTARROWS == 0 => {
            if focus != 0 && is_descendant(dialog, focus) && focus != dialog {
                let back = matches!(msg.wparam, VK_LEFT | VK_UP);
                let next = next_group_item(dialog, focus, back);
                if next != focus {
                    FOCUS_BY_KEYBOARD.store(true, core::sync::atomic::Ordering::Release);
                    set_dialog_focus(dialog, next);
                    FOCUS_BY_KEYBOARD.store(false, core::sync::atomic::Ordering::Release);
                    // An auto radio button the arrows reach is clicked too, checked or not (dialog
                    // `radiotab`: its focus and this click each send BN_CLICKED).
                    if dialog_code(next, 0) & DLGC_RADIOBUTTON != 0
                        && window::style_of(next).unwrap_or(0) & 0xF == BS_AUTORADIOBUTTON
                    {
                        let _ = message::send(next, BM_CLICK, 0, 0);
                    }
                }
            }
            true
        }
        VK_RETURN => {
            let pushed = focus != 0
                && focus != dialog
                && is_descendant(dialog, focus)
                && dialog_code(focus, 0) & (DLGC_DEFPUSHBUTTON | DLGC_UNDEFPUSHBUTTON) != 0;
            let (id, control) = if pushed {
                (get_dlg_ctrl_id_quiet(focus), focus)
            } else {
                let default = message::send(dialog, DM_GETDEFID, 0, 0).unwrap_or(0) as u32;
                let id = if default >> 16 == DC_HASDEFID {
                    default & 0xFFFF
                } else {
                    IDOK
                };
                (id, child_by_id(dialog, id))
            };
            press(dialog, id, control);
            true
        }
        VK_ESCAPE => {
            press(dialog, IDCANCEL, child_by_id(dialog, IDCANCEL));
            true
        }
        _ => false,
    }
}

/// A control's id, the last error untouched.
pub(super) fn get_dlg_ctrl_id_quiet(control: usize) -> u32 {
    window::window_data(control).map_or(0, |data| data.id)
}

/// The command `id` of the button `control` (0 for none) sent to the dialog, as a click of it
/// notifies; a disabled button beeps instead.
fn press(dialog: usize, id: u32, control: usize) {
    if control != 0 && focus::is_window_enabled(control) == 0 {
        crate::sound::message_beep(0);
        return;
    }
    let _ = message::send(
        dialog,
        WM_COMMAND,
        BN_CLICKED << 16 | (id & 0xFFFF),
        control as i32,
    );
}

/// IsDialogMessage's WM_CHAR and WM_SYSCHAR: whether the dialog handled the character (a control
/// that wants characters gets them; Tab, Enter and Esc are the keys'; a mnemonic presses the first
/// control after the focus that has it, round the end, control parents' controls included: a push
/// button's command goes to its parent, the focus staying; another button is clicked; a static's
/// next control, or any other control, is focused). A narrow (`ansi`) character is matched wide.
fn character(dialog: usize, msg: &Msg, ansi: bool) -> bool {
    let code = dialog_code(msg.hwnd as usize, msg as *const Msg as usize);
    if msg.message == WM_CHAR {
        if code & (DLGC_WANTCHARS | DLGC_WANTALLKEYS) != 0 {
            return false;
        }
        if matches!(msg.wparam, 0x09 | 0x0D | 0x1B) {
            return true;
        }
    }
    let unit = if ansi {
        crate::procedure::char_to_wide(msg.message, msg.wparam)
    } else {
        msg.wparam
    };
    let wanted = rtl::cp1252::map_case(unit as u16, true);
    let controls = control_list(dialog);
    let controls = controls.as_slice();
    let count = controls.len();
    let focus = focus::get_focus();
    let start = controls
        .iter()
        .position(|&control| control == focus)
        .map_or(0, |at| at + 1);
    for step in 0..count {
        let control = controls[(start + step) % count];
        if !takes_focus(control, false) || mnemonic(control) != Some(wanted) {
            continue;
        }
        let kind = dialog_code(control, 0);
        if kind & DLGC_STATIC != 0 {
            let next = next_tab_item(dialog, control, false);
            if next != 0 && next != control {
                set_dialog_focus(dialog, next);
            }
        } else if kind & (DLGC_DEFPUSHBUTTON | DLGC_UNDEFPUSHBUTTON) != 0 {
            let parent = window::links(control).map_or(dialog, |links| links.parent as usize);
            press(parent, get_dlg_ctrl_id_quiet(control), control);
        } else if kind & DLGC_BUTTON != 0 {
            let _ = message::send(control, BM_CLICK, 0, 0);
        } else {
            set_dialog_focus(dialog, control);
        }
        return true;
    }
    false
}

/// The character after the first single `&` of the control's text, its case folded to upper.
fn mnemonic(control: usize) -> Option<u16> {
    let text = message::window_text(control)?;
    let text = text.as_slice();
    let mut at = 0;
    while at + 1 < text.len() {
        if text[at] == u16::from(b'&') {
            if text[at + 1] != u16::from(b'&') {
                return Some(rtl::cp1252::map_case(text[at + 1], true));
            }
            at += 1;
        }
        at += 1;
    }
    None
}

/// IsDialogMessageW: [`is_dialog_message`] for a wide message.
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_IsDialogMessageW")]
pub unsafe extern "system" fn is_dialog_message_w(dialog: usize, msg: *const Msg) -> u32 {
    // SAFETY: the caller's MSG.
    let msg = unsafe { In::new(msg) }.read();
    is_dialog_message(dialog, &msg, false) as u32
}

/// IsDialogMessageA: [`is_dialog_message`] for a narrow message.
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_IsDialogMessageA")]
pub unsafe extern "system" fn is_dialog_message_a(dialog: usize, msg: *const Msg) -> u32 {
    // SAFETY: the caller's MSG.
    let msg = unsafe { In::new(msg) }.read();
    is_dialog_message(dialog, &msg, true) as u32
}

/// IsDialogMessage: the unsuffixed name, IsDialogMessageA's alias (Windows 2000's export table
/// carries both).
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_IsDialogMessage")]
pub unsafe extern "system" fn is_dialog_message_alias(dialog: usize, msg: *const Msg) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { is_dialog_message_a(dialog, msg) }
}
