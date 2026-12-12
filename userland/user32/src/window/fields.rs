//! The window's data, its longs and words, and its text: part of [`crate::window`].

use rtl::edge::OutBuf;
use rtl::status::NtStatus;
use rtl::user::{WM_GETTEXT, WM_GETTEXTLENGTH, WM_SETTEXT};
use rtl::window::*;
use rtl::winerror::ERROR_INVALID_INDEX;

use super::*;
use crate::imports::{self};
use crate::procedure::{self, Procedure};
use crate::{answered, failed, failed_with, message, window_error, Out};

// --- The window's data ---------------------------------------------------------------------------

/// The window's own fields, as the window manager holds them.
pub fn window_data(window: usize) -> Result<WindowData, NtStatus> {
    let mut data = WindowData::default();
    imports::query_window(window, QUERY_WINDOW_DATA, &mut data)?;
    Ok(data)
}

/// Whether the window's procedure takes the narrow forms of the messages; none (the last error
/// untouched) for a handle naming no window.
pub fn procedure_is_ansi(window: usize) -> Option<bool> {
    let data = window_data(window).ok()?;
    Some(data.flags & WINDOW_ANSI_PROC != 0)
}

/// The window's procedure as GetWindowLong answers a caller of the narrow (`ansi`) or wide form:
/// its address, or a handle naming it when it takes the other form ([`procedure::value_for`]).
/// The window manager's own procedure answers as DefWindowProc of the caller's form.
fn procedure_value(data: &WindowData, ansi: bool) -> u32 {
    if data.proc == 0 {
        return if ansi {
            message::def_window_proc_a as *const () as usize as u32
        } else {
            message::def_window_proc_w as *const () as usize as u32
        };
    }
    let proc = Procedure {
        address: data.proc,
        ansi: data.flags & WINDOW_ANSI_PROC != 0,
    };
    procedure::value_for(proc, ansi)
}

/// GetWindowLong's core, for a caller of the narrow (`ansi`) or wide form: the field at `index`
/// (GWL_*, or an offset into the extra bytes); 0 with the last error for a failure (1400 for a
/// handle naming no window, 1413 for an index naming no field or bytes past the extra bytes').
/// The last error is untouched otherwise, whatever the value.
fn get_long(window: usize, index: i32, ansi: bool) -> i32 {
    if index == crate::dialog::DWL_DLGPROC {
        if let Some(proc) = crate::dialog::dialog_procedure(window) {
            return procedure::value_for(proc, ansi) as i32;
        }
    }
    if index >= 0 {
        let mut value = 0u32;
        let index = QUERY_WINDOW_EXTRA | index as u32;
        return failed_with(
            imports::query_window(window, index, &mut value),
            window_error,
        )
        .map_or(0, |()| value as i32);
    }
    let Some(data) = answered(window_data(window)) else {
        return 0;
    };
    let value = match index {
        GWL_STYLE => data.style,
        GWL_EXSTYLE => data.ex_style,
        GWL_ID => data.id,
        GWL_USERDATA => data.user_data,
        GWL_HINSTANCE => data.instance,
        GWL_HWNDPARENT => data.parent,
        GWL_WNDPROC => procedure_value(&data, ansi),
        _ => return failed(ERROR_INVALID_INDEX).unwrap_or(0),
    };
    value as i32
}

/// SetWindowLong's core, for a caller of the narrow (`ansi`) or wide form: the field at `index`
/// set to `value`, the messages the change sent received; the value it held (a procedure of the
/// other form as a handle naming it), or 0 with the last error for a failure. A GWL_WNDPROC value
/// that is a handle sets the procedure it names, in that procedure's own form.
fn set_long(window: usize, index: i32, value: i32, ansi: bool) -> i32 {
    if index == crate::dialog::DWL_DLGPROC {
        let proc = procedure::resolve(value as u32, ansi);
        if let Some(previous) = crate::dialog::set_dialog_procedure(window, proc) {
            return procedure::value_for(previous, ansi) as i32;
        }
    }
    let target = if index == GWL_WNDPROC {
        procedure::resolve(value as u32, ansi)
    } else {
        Procedure {
            address: value as u32,
            ansi,
        }
    };
    let answer = imports::set_window_long(window, index, target.address, target.ansi);
    match failed_with(answer, window_error) {
        Some((previous, previous_ansi)) if index == GWL_WNDPROC => {
            let previous = Procedure {
                address: previous,
                ansi: previous_ansi,
            };
            procedure::value_for(previous, ansi) as i32
        }
        Some((previous, _)) => previous as i32,
        None => 0,
    }
}

/// GetWindowLongA: the window's field at `index` (GWL_*, or an offset into its extra bytes), a
/// wide procedure as a handle naming it; 0 with the last error for a failure.
#[unsafe(export_name = "f2k_export_GetWindowLongA")]
pub extern "system" fn get_window_long_a(window: usize, index: i32) -> i32 {
    get_long(window, index, true)
}

/// GetWindowLongW: GetWindowLongA's, a narrow procedure as a handle naming it.
#[unsafe(export_name = "f2k_export_GetWindowLongW")]
pub extern "system" fn get_window_long_w(window: usize, index: i32) -> i32 {
    get_long(window, index, false)
}

/// SetWindowLongA: the window's field at `index` set (GWL_WNDPROC subclasses the window with a
/// narrow procedure, or the one a handle names); the value it held, or 0 with the last error.
#[unsafe(export_name = "f2k_export_SetWindowLongA")]
pub extern "system" fn set_window_long_a(window: usize, index: i32, value: i32) -> i32 {
    set_long(window, index, value, true)
}

/// SetWindowLongW: SetWindowLongA's, a procedure given as an address taking the wide forms.
#[unsafe(export_name = "f2k_export_SetWindowLongW")]
pub extern "system" fn set_window_long_w(window: usize, index: i32, value: i32) -> i32 {
    set_long(window, index, value, false)
}

/// GetWindowWord: the word at offset `index` of the window's extra bytes; 0 with the last error
/// for a failure (1413 for a negative offset or one past the extra bytes).
#[unsafe(export_name = "f2k_export_GetWindowWord")]
pub extern "system" fn get_window_word(window: usize, index: i32) -> u16 {
    if index < 0 {
        return match answered(window_data(window)) {
            Some(_) => failed(ERROR_INVALID_INDEX).unwrap_or(0),
            None => 0,
        };
    }
    let mut value = 0u16;
    let index = QUERY_WINDOW_EXTRA | index as u32;
    failed_with(
        imports::query_window(window, index, &mut value),
        window_error,
    )
    .map_or(0, |()| value)
}

/// SetWindowWord: the word at offset `index` of the window's extra bytes set; the word it held,
/// or 0 with the last error for a failure.
#[unsafe(export_name = "f2k_export_SetWindowWord")]
pub extern "system" fn set_window_word(window: usize, index: i32, value: u32) -> u16 {
    failed_with(
        imports::set_window_word(window, index, value as u16),
        window_error,
    )
    .unwrap_or(0)
}

/// IsWindowUnicode: whether the window's procedure takes the wide forms of the messages; FALSE
/// with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_IsWindowUnicode")]
pub extern "system" fn is_window_unicode(window: usize) -> u32 {
    answered(window_data(window)).is_some_and(|data| data.flags & WINDOW_ANSI_PROC == 0) as u32
}

/// GetWindowThreadProcessId: the client id of the window's thread, and of its process into
/// `process` when it is not NULL; 0 for a handle naming no window (1400).
///
/// # Safety
///
/// `process` is NULL or the caller's DWORD.
#[unsafe(export_name = "f2k_export_GetWindowThreadProcessId")]
pub unsafe extern "system" fn get_window_thread_process_id(
    window: usize,
    process: *mut u32,
) -> u32 {
    let mut ids = WindowThread::default();
    if answered(imports::query_window(window, QUERY_WINDOW_THREAD, &mut ids)).is_none() {
        return 0;
    }
    if !process.is_null() {
        // SAFETY: the caller's DWORD.
        unsafe { Out::new(process) }.set(ids.process);
    }
    ids.thread
}

// --- The window's text ---------------------------------------------------------------------------

/// Whether the window is another process's (its text read as held, not asked for); none, with
/// 1400, for a handle naming no window.
fn text_held_elsewhere(window: usize) -> Option<bool> {
    answered(window_data(window)).map(|data| data.flags & WINDOW_OTHER_PROCESS != 0)
}

/// GetWindowTextW: the window's text into the caller's buffer of `max` units, cut to leave room for
/// the terminator, terminated: the units copied before it. The procedure answers it (WM_GETTEXT),
/// another process's window's text is read as held. A positive `max` empties the buffer first; a
/// count of 0 or less copies nothing and sends nothing. 0 with 1400 for a handle naming no window.
///
/// # Safety
///
/// `buffer` holds `max` units the call may write, as for the platform's.
#[unsafe(export_name = "f2k_export_GetWindowTextW")]
pub unsafe extern "system" fn get_window_text_w(window: usize, buffer: *mut u16, max: i32) -> i32 {
    let max = max.max(0) as usize;
    // SAFETY: the caller's buffer of `max` units.
    let mut out = unsafe { OutBuf::new(buffer, max) };
    if max > 0 {
        out.set(0, 0);
    }
    let Some(elsewhere) = text_held_elsewhere(window) else {
        return 0;
    };
    if max == 0 {
        return 0;
    }
    if elsewhere {
        let text = message::window_text(window).unwrap_or_default();
        let text = text.as_slice();
        let length = text.len().min(max - 1);
        out.put(&text[..length]);
        out.set(length, 0);
        return length as i32;
    }
    let buffer = out.as_mut_ptr() as i32;
    message::send_as(window, WM_GETTEXT, max as u32, buffer, false).unwrap_or(0)
}

/// InternalGetWindowText: the window's text as the window manager holds it (any process's window,
/// no WM_GETTEXT sent) into the caller's buffer of `max` units, cut to leave room for the
/// terminator, terminated: the units copied before it. The buffer's first unit is a terminator
/// whatever `max` says, a count of 0 or 1 included, as the wintext capture shows Windows 2000's; 0
/// with 1400 for a handle naming no window.
///
/// # Safety
///
/// `buffer` holds `max` units the call may write, and at least one, as for the platform's.
#[unsafe(export_name = "f2k_export_InternalGetWindowText")]
pub unsafe extern "system" fn internal_get_window_text(
    window: usize,
    buffer: *mut u16,
    max: i32,
) -> i32 {
    if buffer.is_null() {
        return 0;
    }
    let max = max.max(0) as usize;
    // SAFETY: the caller's buffer of `max` units, its first unit always written.
    let mut out = unsafe { OutBuf::new(buffer, max.max(1)) };
    out.set(0, 0);
    let Some(text) = message::window_text(window) else {
        return failed(crate::ERROR_INVALID_WINDOW_HANDLE).unwrap_or(0);
    };
    let text = text.as_slice();
    let length = text.len().min(max.saturating_sub(1));
    out.put(&text[..length]);
    out.set(length, 0);
    length as i32
}

/// GetWindowTextA: GetWindowTextW's, into a buffer of `max` bytes, the text in the narrow form.
///
/// # Safety
///
/// `buffer` holds `max` bytes the call may write, as for the platform's.
#[unsafe(export_name = "f2k_export_GetWindowTextA")]
pub unsafe extern "system" fn get_window_text_a(window: usize, buffer: *mut u8, max: i32) -> i32 {
    let max = max.max(0) as usize;
    // SAFETY: the caller's buffer of `max` bytes.
    let mut out = unsafe { OutBuf::new(buffer, max) };
    if max > 0 {
        out.set(0, 0);
    }
    let Some(elsewhere) = text_held_elsewhere(window) else {
        return 0;
    };
    if max == 0 {
        return 0;
    }
    if elsewhere {
        let text = message::window_text(window).unwrap_or_default();
        return procedure::put_narrow(&mut out, text.as_slice()) as i32;
    }
    let buffer = out.as_mut_ptr() as i32;
    message::send_as(window, WM_GETTEXT, max as u32, buffer, true).unwrap_or(0)
}

/// GetWindowTextLengthW: the window's text's length in units, as its procedure answers it
/// (WM_GETTEXTLENGTH; another process's window's text as held); 0 with 1400 for a handle naming
/// no window.
#[unsafe(export_name = "f2k_export_GetWindowTextLengthW")]
pub extern "system" fn get_window_text_length_w(window: usize) -> i32 {
    match text_held_elsewhere(window) {
        None => 0,
        Some(true) => message::window_text(window).map_or(0, |text| text.as_slice().len() as i32),
        Some(false) => message::send_as(window, WM_GETTEXTLENGTH, 0, 0, false).unwrap_or(0),
    }
}

/// GetWindowTextLengthA: GetWindowTextLengthW's, in bytes of the narrow form.
#[unsafe(export_name = "f2k_export_GetWindowTextLengthA")]
pub extern "system" fn get_window_text_length_a(window: usize) -> i32 {
    match text_held_elsewhere(window) {
        None => 0,
        Some(true) => message::window_text(window)
            .map_or(0, |text| procedure::narrow_length(text.as_slice()) as i32),
        Some(false) => message::send_as(window, WM_GETTEXTLENGTH, 0, 0, true).unwrap_or(0),
    }
}

/// SetWindowTextW: the window's procedure sent WM_SETTEXT with the text at `text` (null: the empty
/// text), handed over as it is; TRUE whatever it answers (the wintext capture's refusing
/// procedure's call answers TRUE), FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_SetWindowTextW")]
pub extern "system" fn set_window_text_w(window: usize, text: usize) -> u32 {
    if text_held_elsewhere(window).is_none() {
        return 0;
    }
    message::send_as(window, WM_SETTEXT, 0, text as i32, false).is_some() as u32
}

/// SetWindowTextA: SetWindowTextW's, the text in the narrow form.
#[unsafe(export_name = "f2k_export_SetWindowTextA")]
pub extern "system" fn set_window_text_a(window: usize, text: usize) -> u32 {
    if text_held_elsewhere(window).is_none() {
        return 0;
    }
    message::send_as(window, WM_SETTEXT, 0, text as i32, true).is_some() as u32
}
