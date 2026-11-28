//! DefDlgProc: the dialog class's procedure.

use rtl::user::*;

use super::controls::check_default_button;
use super::state::{
    change_flags,
    procedure_for_messages,
    read_long,
    read_word,
    write_long,
    write_word,
    DEFAULT_ID,
    FLAGS,
    FOCUS_SAVE,
    FONT,
    HAS_DEFAULT,
};
use super::*;
use crate::imports;
use crate::procedure;
use crate::{focus, message, window};

/// Whether the dialog procedure's own answer to `message` is the message's (DefDlgProc answers it
/// as it is), rather than TRUE for "handled" with the answer in DWL_MSGRESULT.
fn answers_directly(message: u32) -> bool {
    matches!(
        message,
        WM_INITDIALOG
            | WM_COMPAREITEM
            | WM_VKEYTOITEM
            | WM_CHARTOITEM
            | WM_QUERYDRAGICON
            | WM_CTLCOLORMSGBOX..=WM_CTLCOLORSTATIC
    )
}

/// DefDlgProc's core, for a narrow (`ansi`) or wide message: the dialog procedure first
/// (translated when it takes the other form); a nonzero answer handled the message (that answer
/// for the messages that answer directly, else DWL_MSGRESULT). On FALSE, the dialog's default:
/// WM_ERASEBKGND fills the client area with the WM_CTLCOLORDLG brush, WM_ACTIVATE saves or
/// restores the focus, WM_SETFOCUS goes to the saved control or the first, WM_CLOSE posts
/// IDCANCEL, DM_GETDEFID and DM_SETDEFID the default button, WM_NEXTDLGCTL moves the focus,
/// WM_GETFONT the dialog's font; the rest the default window procedure's. WM_NCDESTROY deletes the
/// font the dialog manager made.
fn default_dialog(dialog: usize, message: u32, wparam: u32, lparam: i32, ansi: bool) -> i32 {
    if let Some(proc) = procedure_for_messages(dialog).filter(|proc| proc.address != 0) {
        let answer = procedure::call(proc, ansi, dialog as u32, message, wparam, lparam);
        if message == WM_NCDESTROY {
            release_font(dialog);
        }
        if answer != 0 {
            if answers_directly(message) {
                return answer;
            }
            return if window::is_window_alive(dialog) {
                read_long(dialog, DWL_MSGRESULT) as i32
            } else {
                0
            };
        }
        if !window::is_window_alive(dialog) {
            return 0;
        }
    } else if message == WM_NCDESTROY {
        release_font(dialog);
    }
    match message {
        WM_ERASEBKGND => {
            let dc = wparam as usize;
            let brush = message::send(dialog, WM_CTLCOLORDLG, wparam, dialog as i32).unwrap_or(0);
            if let Some(client) = window::client_rect(dialog) {
                crate::draw::fill(dc, client, brush as usize);
            }
            1
        }
        WM_ACTIVATE => {
            if wparam & 0xFFFF == WA_INACTIVE {
                save_focus(dialog);
            } else if restore_focus(dialog) {
                return 0;
            }
            message::default_procedure(dialog, message, wparam, lparam, ansi)
        }
        WM_SETFOCUS => {
            if !restore_focus(dialog) {
                let first = next_tab_item(dialog, 0, false);
                if first != 0 {
                    set_dialog_focus(dialog, first);
                }
            }
            0
        }
        WM_CLOSE => {
            let cancel = child_by_id(dialog, IDCANCEL);
            if cancel == 0 || focus::is_window_enabled(cancel) != 0 {
                let _ = imports::post_message(
                    dialog,
                    WM_COMMAND,
                    BN_CLICKED << 16 | IDCANCEL,
                    cancel as i32,
                );
            }
            0
        }
        DM_GETDEFID => {
            if read_word(dialog, FLAGS) & HAS_DEFAULT != 0 {
                (DC_HASDEFID << 16 | u32::from(read_word(dialog, DEFAULT_ID))) as i32
            } else {
                0
            }
        }
        DM_SETDEFID => {
            write_word(dialog, DEFAULT_ID, wparam as u16);
            change_flags(dialog, HAS_DEFAULT, 0);
            let focus = focus::get_focus();
            check_default_button(
                dialog,
                if is_descendant(dialog, focus) {
                    focus
                } else {
                    0
                },
            );
            1
        }
        DM_REPOSITION => 0,
        WM_NEXTDLGCTL => {
            let target = if lparam & 0xFFFF != 0 {
                wparam as usize
            } else {
                next_tab_item(dialog, focus::get_focus(), wparam != 0)
            };
            if target != 0 {
                set_dialog_focus(dialog, target);
            }
            0
        }
        WM_GETFONT => read_long(dialog, FONT) as i32,
        _ => message::default_procedure(dialog, message, wparam, lparam, ansi),
    }
}

/// The dialog's record dropped and the font the dialog manager made for it deleted (at its
/// WM_NCDESTROY).
fn release_font(dialog: usize) {
    if let Some(font) = kept::forget(dialog) {
        imports::delete_object(font as usize);
    }
}

/// The dialog's focus control kept for its next activation (its WM_ACTIVATE going inactive).
fn save_focus(dialog: usize) {
    let focus = focus::get_focus();
    if focus != 0 && is_descendant(dialog, focus) {
        write_long(dialog, FOCUS_SAVE, focus as u32);
    }
}

/// The focus back to the control the dialog kept, when it still is one of its enabled controls;
/// whether it went.
fn restore_focus(dialog: usize) -> bool {
    let saved = read_long(dialog, FOCUS_SAVE) as usize;
    if saved == 0 || !is_descendant(dialog, saved) || focus::is_window_enabled(saved) == 0 {
        return false;
    }
    focus::set_focus(saved);
    true
}

/// DefDlgProcA: the dialog class's procedure for a narrow message.
#[unsafe(export_name = "f2k_export_DefDlgProcA")]
pub extern "system" fn def_dlg_proc_a(
    dialog: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    default_dialog(dialog, message, wparam, lparam, true)
}

/// DefDlgProcW: the dialog class's procedure for a wide message.
#[unsafe(export_name = "f2k_export_DefDlgProcW")]
pub extern "system" fn def_dlg_proc_w(
    dialog: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    default_dialog(dialog, message, wparam, lparam, false)
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::dialog::testkit::*;

    /// The dialog capture's main dialog's push buttons: OK (id 1, BS_DEFPUSHBUTTON) and Cancel
    /// (id 2), then a third push button (id 3), each a tab stop; a dialog procedure answering
    /// FALSE.
    fn push_button_dialog() -> usize {
        crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let control = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
        let template = button_template(
            WS_POPUP | WS_VISIBLE,
            &[
                (control | WS_GROUP | BS_DEFPUSHBUTTON, 1, 0x80),
                (control, 2, 0x80),
                (control, 3, 0x80),
            ],
        );
        fn nothing(_window: u32, _message: u32, _wparam: u32, _lparam: i32) -> i32 {
            0
        }
        let proc = crate::imports::host::procedure(nothing) as usize;
        // SAFETY: the template above, whole.
        let dialog = unsafe {
            create_dialog_indirect_param_w(0x40_0000, template.as_ptr().cast(), 0, proc, 0)
        };
        assert_ne!(dialog, 0);
        dialog
    }

    /// A dialog procedure answering TRUE has DefDlgProc answer the DWL_MSGRESULT it set; one
    /// answering FALSE has it answer the default window procedure's (0 for a WM_USER message),
    /// DWL_MSGRESULT keeping what the procedure set (the wndlong capture's `dialog` block: 55 and
    /// TRUE answer 55, 66 and FALSE answer 0 and leave 0x42).
    ///
    /// Pins: user32.DefDlgProcW, user32.DefDlgProcA
    #[test]
    fn a_true_answer_is_dwl_msgresult_and_a_false_one_the_default() {
        const WM_RESULT_TRUE: u32 = WM_USER + 2;
        const WM_RESULT_FALSE: u32 = WM_USER + 3;
        fn results(window: u32, message: u32, _wparam: u32, _lparam: i32) -> i32 {
            match message {
                WM_RESULT_TRUE => {
                    write_long(window as usize, DWL_MSGRESULT, 55);
                    1
                }
                WM_RESULT_FALSE => {
                    write_long(window as usize, DWL_MSGRESULT, 66);
                    0
                }
                _ => 0,
            }
        }
        crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let proc = crate::imports::host::procedure(results) as usize;
        let template = button_template(WS_POPUP, &[]);
        // SAFETY: the template above, whole.
        let dialog = unsafe {
            create_dialog_indirect_param_w(0x40_0000, template.as_ptr().cast(), 0, proc, 0)
        };
        assert_ne!(dialog, 0);
        assert_eq!(read_long(dialog, DWL_MSGRESULT), 0);
        assert_eq!(def_dlg_proc_w(dialog, WM_RESULT_TRUE, 0, 0), 55);
        assert_eq!(read_long(dialog, DWL_MSGRESULT), 55);
        assert_eq!(def_dlg_proc_w(dialog, WM_RESULT_FALSE, 0, 0), 0);
        assert_eq!(read_long(dialog, DWL_MSGRESULT), 0x42);
        // The narrow form the same.
        assert_eq!(def_dlg_proc_a(dialog, WM_RESULT_TRUE, 0, 0), 55);
        assert_eq!(def_dlg_proc_a(dialog, WM_RESULT_FALSE, 0, 0), 0);
        window::destroy_window(dialog);
    }

    /// DM_GETDEFID answers DC_HASDEFID and the template's BS_DEFPUSHBUTTON's id (the dialog
    /// capture's `keys` block: "has one yes id=1"); DM_SETDEFID makes another control's id the
    /// default.
    ///
    /// Pins: user32.DefDlgProcW, user32.DefDlgProcA
    #[test]
    fn dm_getdefid_answers_the_default_push_buttons_id() {
        let dialog = push_button_dialog();
        let has = |id: u32| (DC_HASDEFID << 16 | id) as i32;
        assert_eq!(def_dlg_proc_w(dialog, DM_GETDEFID, 0, 0), has(1));
        assert_eq!(def_dlg_proc_w(dialog, DM_SETDEFID, 3, 0), 1);
        assert_eq!(def_dlg_proc_w(dialog, DM_GETDEFID, 0, 0), has(3));
        assert_eq!(def_dlg_proc_a(dialog, DM_GETDEFID, 0, 0), has(3));
        window::destroy_window(dialog);
    }

    /// WM_CLOSE posts the dialog the IDCANCEL command (BN_CLICKED, the Cancel button's handle),
    /// and answers 0.
    ///
    /// Pins: user32.DefDlgProcW
    #[test]
    fn wm_close_posts_idcancel() {
        use crate::imports::host::wm;
        let dialog = push_button_dialog();
        let cancel = child_by_id(dialog, IDCANCEL);
        assert_ne!(cancel, 0);
        wm(|wm| wm.posted.clear());
        assert_eq!(def_dlg_proc_w(dialog, WM_CLOSE, 0, 0), 0);
        let posted: std::vec::Vec<(u32, u32, u32, i32)> = wm(|wm| {
            wm.posted
                .iter()
                .map(|m| (m.hwnd, m.message, m.wparam, m.lparam))
                .collect()
        });
        assert_eq!(
            posted,
            [(
                dialog as u32,
                WM_COMMAND,
                BN_CLICKED << 16 | IDCANCEL,
                cancel as i32
            )]
        );
        wm(|wm| wm.posted.clear());
        window::destroy_window(dialog);
    }

    /// A dialog of three tab-stop controls (ids 1 to 3) of the test's own default-procedure class:
    /// the dialog and its controls. (Not buttons: a button's WM_SETFOCUS and WM_KILLFOCUS draw,
    /// which the host stand-ins do not carry.)
    fn plain_control_dialog() -> (usize, [usize; 3]) {
        crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let class_name = register_plain_class("F2KDlgPlain", 0);
        let mut words: std::vec::Vec<u16> = std::vec::Vec::new();
        dword(&mut words, WS_POPUP | WS_VISIBLE);
        dword(&mut words, 0);
        words.extend([3, 0, 0, 100, 60, 0, 0xFFFF, 0x8002, 0]);
        for id in 1..=3u16 {
            if words.len() % 2 != 0 {
                words.push(0);
            }
            dword(&mut words, WS_CHILD | WS_VISIBLE | WS_TABSTOP);
            dword(&mut words, 0);
            words.extend([4, 4 + 16 * id, 40, 14, id]);
            words.extend_from_slice(&class_name);
            words.extend([0, 0]);
        }
        let template: std::vec::Vec<u32> = words
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 16)
            .collect();
        // SAFETY: the template above, whole.
        let dialog =
            unsafe { create_dialog_indirect_param_w(0x40_0000, template.as_ptr().cast(), 0, 0, 0) };
        assert_ne!(dialog, 0);
        let controls = [1, 2, 3].map(|id| child_by_id(dialog, id));
        assert!(controls.iter().all(|&control| control != 0));
        (dialog, controls)
    }

    /// WM_NEXTDLGCTL moves the focus to the next tab stop (wParam 0), the previous one (wParam
    /// nonzero), or the control wParam names (lParam's low word nonzero); it answers 0.
    ///
    /// Pins: user32.DefDlgProcW
    #[test]
    fn wm_nextdlgctl_moves_the_focus() {
        let (dialog, [first, second, third]) = plain_control_dialog();
        set_dialog_focus(dialog, first);
        assert_eq!(focus::get_focus(), first);
        assert_eq!(def_dlg_proc_w(dialog, WM_NEXTDLGCTL, 0, 0), 0);
        assert_eq!(focus::get_focus(), second);
        assert_eq!(def_dlg_proc_w(dialog, WM_NEXTDLGCTL, 1, 0), 0);
        assert_eq!(focus::get_focus(), first);
        assert_eq!(def_dlg_proc_w(dialog, WM_NEXTDLGCTL, third as u32, 1), 0);
        assert_eq!(focus::get_focus(), third);
        window::destroy_window(dialog);
    }

    /// WM_ACTIVATE going inactive keeps the dialog's focus control (one SetFocus moved the focus
    /// to, not the dialog manager), and going active again brings the focus back to it (answering
    /// 0); WM_SETFOCUS to the dialog does the same.
    ///
    /// Pins: user32.DefDlgProcW
    #[test]
    fn activation_saves_and_restores_the_focus() {
        let (dialog, [_, second, third]) = plain_control_dialog();
        set_dialog_focus(dialog, second);
        focus::set_focus(third);
        def_dlg_proc_w(dialog, WM_ACTIVATE, WA_INACTIVE, 0);
        focus::set_focus(0);
        assert_eq!(focus::get_focus(), 0);
        assert_eq!(def_dlg_proc_w(dialog, WM_ACTIVATE, 1, 0), 0);
        assert_eq!(focus::get_focus(), third);
        focus::set_focus(0);
        assert_eq!(def_dlg_proc_w(dialog, WM_SETFOCUS, 0, 0), 0);
        assert_eq!(focus::get_focus(), third);
        window::destroy_window(dialog);
    }
}
