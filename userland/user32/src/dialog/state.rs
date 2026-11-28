//! A dialog's state in its extra bytes: the dialog manager's offsets and flags, their accessors,
//! and the dialog procedure (DWL_DLGPROC).

use rtl::window::{QUERY_WINDOW_EXTRA, WINDOW_DIALOG};

use super::*;
use crate::imports;
use crate::procedure::Procedure;
use crate::window;

/// The dialog manager's part of the extra bytes, after DWL_USER: the control the focus goes back
/// to when the dialog is activated again, EndDialog's result, the flags (a WORD), the default
/// button's id (a WORD), the dialog's font, and its base units (a WORD: the width unit in the low
/// byte, the height unit in the high one; 0 for the system font's).
pub(super) const FOCUS_SAVE: i32 = 12;
pub(super) const RESULT: i32 = 16;
pub(super) const FLAGS: i32 = 20;
pub(super) const DEFAULT_ID: i32 = 22;
pub(super) const FONT: i32 = 24;
pub(super) const UNITS: i32 = 28;

/// The flags: EndDialog was called; the dialog procedure takes the narrow forms of the messages;
/// the default button's id is set.
pub(super) const ENDED: u16 = 0x0001;
pub(super) const ANSI_PROC: u16 = 0x0002;
pub(super) const HAS_DEFAULT: u16 = 0x0008;

/// A 32-bit value of `window`'s extra bytes at `offset` (0 when it cannot be read).
pub(super) fn read_long(window: usize, offset: i32) -> u32 {
    let mut value = 0u32;
    let _ = imports::query_window(window, QUERY_WINDOW_EXTRA | offset as u32, &mut value);
    value
}

/// A 16-bit value of `window`'s extra bytes at `offset` (0 when it cannot be read).
pub(super) fn read_word(window: usize, offset: i32) -> u16 {
    let mut value = 0u16;
    let _ = imports::query_window(window, QUERY_WINDOW_EXTRA | offset as u32, &mut value);
    value
}

/// `window`'s extra bytes at `offset` set to a 32-bit value; the value they held.
pub(super) fn write_long(window: usize, offset: i32, value: u32) -> u32 {
    imports::set_window_long(window, offset, value, false).map_or(0, |(previous, _)| previous)
}

/// `window`'s extra bytes at `offset` set to a 16-bit value.
pub(super) fn write_word(window: usize, offset: i32, value: u16) {
    let _ = imports::set_window_word(window, offset, value);
}

/// The dialog's flags changed: `set` set, `clear` cleared.
pub(super) fn change_flags(dialog: usize, set: u16, clear: u16) {
    let flags = read_word(dialog, FLAGS);
    write_word(dialog, FLAGS, (flags | set) & !clear);
}

/// Whether `window` is a dialog (the dialog manager marked it so).
pub fn is_dialog(window: usize) -> bool {
    window::window_data(window).is_ok_and(|data| data.flags & WINDOW_DIALOG != 0)
}

/// The dialog procedure of the dialog `window` (its address 0 for none yet), in its own form; none
/// for a window that is no dialog, or none at all (GetWindowLong's DWL_DLGPROC).
pub fn dialog_procedure(window: usize) -> Option<Procedure> {
    let data = window::window_data(window).ok()?;
    (data.flags & WINDOW_DIALOG != 0).then(|| Procedure {
        address: read_long(window, DWL_DLGPROC),
        ansi: read_word(window, FLAGS) & ANSI_PROC != 0,
    })
}

/// DefDlgProc's dialog procedure for `window`: [`dialog_procedure`]'s, or, for a dialog the window
/// manager has freed already, the one the dialog manager kept (its destruction's messages).
pub(super) fn procedure_for_messages(window: usize) -> Option<Procedure> {
    match window::window_data(window) {
        Ok(_) => dialog_procedure(window),
        Err(_) => kept::procedure(window).map(|(address, ansi)| Procedure { address, ansi }),
    }
}

/// The dialog `window`'s procedure set to `proc` (SetWindowLong's DWL_DLGPROC), the one it had
/// answered; none for a window that is no dialog.
pub fn set_dialog_procedure(window: usize, proc: Procedure) -> Option<Procedure> {
    if !is_dialog(window) {
        return None;
    }
    let previous = dialog_procedure(window)?;
    write_long(window, DWL_DLGPROC, proc.address);
    if proc.ansi {
        change_flags(window, ANSI_PROC, 0);
    } else {
        change_flags(window, 0, ANSI_PROC);
    }
    kept::set_procedure(window, proc.address, proc.ansi);
    Some(previous)
}
