//! The GetDlgItem family: the calls on a dialog's controls by id.

use rtl::edge::OutBuf;
use rtl::user::*;
use rtl::window::WindowData;
use rtl::winerror::ERROR_CONTROL_ID_NOT_FOUND;

use super::controls::{control_list, takes_focus};
use super::*;
use crate::{answered, failed, message, window};

/// GetDlgItem: the dialog's control with the id `id`; NULL with 1400 for a handle naming no window,
/// 1421 for no control of that id.
#[unsafe(export_name = "f2k_export_GetDlgItem")]
pub extern "system" fn get_dlg_item(dialog: usize, id: i32) -> usize {
    if answered(window::links(dialog)).is_none() {
        return 0;
    }
    match child_by_id(dialog, id as u32) {
        0 => failed(ERROR_CONTROL_ID_NOT_FOUND).unwrap_or(0),
        control => control,
    }
}

/// GetDlgCtrlID: the window's id (GWL_ID: a control's id; a top-level window's menu, 0 for a
/// dialog); 0 with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_GetDlgCtrlID")]
pub extern "system" fn get_dlg_ctrl_id(window: usize) -> i32 {
    answered(window::window_data(window)).map_or(0, |data: WindowData| data.id as i32)
}

/// SetDlgItemTextW: the control's text set (SetWindowTextW); TRUE, or FALSE with the last error
/// (1421 for no control of that id).
#[unsafe(export_name = "f2k_export_SetDlgItemTextW")]
pub extern "system" fn set_dlg_item_text_w(dialog: usize, id: i32, text: *const u16) -> u32 {
    match get_dlg_item(dialog, id) {
        0 => 0,
        control => window::set_window_text_w(control, text as usize),
    }
}

/// SetDlgItemTextA: SetDlgItemTextW's, the text narrow.
#[unsafe(export_name = "f2k_export_SetDlgItemTextA")]
pub extern "system" fn set_dlg_item_text_a(dialog: usize, id: i32, text: *const u8) -> u32 {
    match get_dlg_item(dialog, id) {
        0 => 0,
        control => window::set_window_text_a(control, text as usize),
    }
}

/// GetDlgItemTextW: the control's text into the caller's buffer of `max` units (GetWindowTextW):
/// the units copied; 0 with the last error for no control of that id, the buffer's first unit a
/// terminator when it has room.
///
/// # Safety
///
/// `buffer` holds `max` units the call may write, as for the platform's.
#[unsafe(export_name = "f2k_export_GetDlgItemTextW")]
pub unsafe extern "system" fn get_dlg_item_text_w(
    dialog: usize,
    id: i32,
    buffer: *mut u16,
    max: i32,
) -> u32 {
    match get_dlg_item(dialog, id) {
        0 => {
            if max > 0 {
                // SAFETY: the caller's buffer of `max` units.
                unsafe { OutBuf::new(buffer, max as usize) }.set(0, 0);
            }
            0
        }
        // SAFETY: the caller's contract.
        control => unsafe { window::get_window_text_w(control, buffer, max) as u32 },
    }
}

/// GetDlgItemTextA: GetDlgItemTextW's, into a buffer of `max` bytes, the text narrow.
///
/// # Safety
///
/// `buffer` holds `max` bytes the call may write, as for the platform's.
#[unsafe(export_name = "f2k_export_GetDlgItemTextA")]
pub unsafe extern "system" fn get_dlg_item_text_a(
    dialog: usize,
    id: i32,
    buffer: *mut u8,
    max: i32,
) -> u32 {
    match get_dlg_item(dialog, id) {
        0 => {
            if max > 0 {
                // SAFETY: the caller's buffer of `max` bytes.
                unsafe { OutBuf::new(buffer, max as usize) }.set(0, 0);
            }
            0
        }
        // SAFETY: the caller's contract.
        control => unsafe { window::get_window_text_a(control, buffer, max) as u32 },
    }
}

/// SendDlgItemMessageW: the message sent to the control, its answer; 0 with the last error for no
/// control of that id.
#[unsafe(export_name = "f2k_export_SendDlgItemMessageW")]
pub extern "system" fn send_dlg_item_message_w(
    dialog: usize,
    id: i32,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    match get_dlg_item(dialog, id) {
        0 => 0,
        control => message::send_message_w(control, message, wparam, lparam),
    }
}

/// SendDlgItemMessageA: SendDlgItemMessageW's, the message the narrow caller's (its text
/// arguments ANSI).
#[unsafe(export_name = "f2k_export_SendDlgItemMessageA")]
pub extern "system" fn send_dlg_item_message_a(
    dialog: usize,
    id: i32,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    match get_dlg_item(dialog, id) {
        0 => 0,
        control => message::send_message_a(control, message, wparam, lparam),
    }
}

/// The control of the dialog the walks start from: `control` when it is below the dialog (not the
/// dialog itself), none otherwise (a window outside the dialog starts the walk as no control
/// does).
fn walk_start(dialog: usize, control: usize) -> Option<usize> {
    (control != 0 && control != dialog && is_descendant(dialog, control)).then_some(control)
}

/// GetNextDlgTabItem: the visible, enabled tab stop after `control` in the dialog (before it with
/// `previous`), round the end ([`next_tab_item`]); from no control (or one outside the dialog) the
/// first, and NULL backwards, as the dialog2 capture shows. NULL with 1400 for a handle naming no
/// window.
#[unsafe(export_name = "f2k_export_GetNextDlgTabItem")]
pub extern "system" fn get_next_dlg_tab_item(
    dialog: usize,
    control: usize,
    previous: u32,
) -> usize {
    if answered(window::links(dialog)).is_none() {
        return 0;
    }
    match walk_start(dialog, control) {
        Some(from) => next_tab_item(dialog, from, previous != 0),
        None if previous != 0 => 0,
        None => next_tab_item(dialog, 0, false),
    }
}

/// GetNextDlgGroupItem: the visible, enabled control after `control` in its group (before it with
/// `previous`), round the group's end ([`next_group_item`]); from no control (or one outside the
/// dialog) the dialog's first visible, enabled control, and NULL backwards, as the dialog2 capture
/// shows. NULL with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_GetNextDlgGroupItem")]
pub extern "system" fn get_next_dlg_group_item(
    dialog: usize,
    control: usize,
    previous: u32,
) -> usize {
    if answered(window::links(dialog)).is_none() {
        return 0;
    }
    match walk_start(dialog, control) {
        Some(from) => next_group_item(dialog, from, previous != 0),
        None if previous != 0 => 0,
        None => control_list(dialog)
            .as_slice()
            .iter()
            .copied()
            .find(|&control| takes_focus(control, false))
            .unwrap_or(0),
    }
}

/// SetDlgItemInt: the control's text set to `value` in decimal, signed (a minus sign for a
/// negative value) or unsigned; TRUE, or FALSE with the last error for no control of that id.
#[unsafe(export_name = "f2k_export_SetDlgItemInt")]
pub extern "system" fn set_dlg_item_int(dialog: usize, id: i32, value: u32, signed: u32) -> u32 {
    let mut units = [0u16; 12];
    format_int(value, signed != 0, &mut units);
    set_dlg_item_text_w(dialog, id, units.as_ptr())
}

/// `value` in decimal into `out`, NUL-terminated.
fn format_int(value: u32, signed: bool, out: &mut [u16; 12]) {
    let negative = signed && (value as i32) < 0;
    let mut magnitude = if negative {
        (value as i32).unsigned_abs()
    } else {
        value
    };
    let mut digits = [0u16; 10];
    let mut count = 0;
    loop {
        digits[count] = b'0' as u16 + (magnitude % 10) as u16;
        count += 1;
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    let mut at = 0;
    if negative {
        out[0] = b'-' as u16;
        at = 1;
    }
    for index in (0..count).rev() {
        out[at] = digits[index];
        at += 1;
    }
    out[at] = 0;
}

/// GetDlgItemInt's reading of a text, as the dialog capture shows Windows 2000's: leading spaces
/// passed over; a minus sign for a signed reading; the decimal digits; anything after them (a
/// space too) leaves the value read but untranslated. No digits, a value past 32 bits, or a signed
/// value past the positive range is 0, untranslated; a signed negative value past -2147483647 is
/// read but untranslated. The answer is the value and whether it translated.
pub fn parse_int(text: &[u16], signed: bool) -> (u32, bool) {
    let mut at = 0;
    while text.get(at) == Some(&(b' ' as u16)) {
        at += 1;
    }
    let negative = signed && text.get(at) == Some(&(b'-' as u16));
    if negative {
        at += 1;
    }
    let start = at;
    let mut magnitude = 0u64;
    while let Some(&unit) = text.get(at) {
        let digit = u64::from(unit).wrapping_sub(u64::from(b'0'));
        if digit > 9 {
            break;
        }
        magnitude = magnitude * 10 + digit;
        if magnitude > u64::from(u32::MAX) {
            return (0, false);
        }
        at += 1;
    }
    if at == start {
        return (0, false);
    }
    let whole = at == text.len();
    if !signed {
        return (magnitude as u32, whole);
    }
    if !negative {
        return if magnitude > 0x7FFF_FFFF {
            (0, false)
        } else {
            (magnitude as u32, whole)
        };
    }
    if magnitude > 0x8000_0000 {
        return (0, false);
    }
    (
        (magnitude as u32).wrapping_neg(),
        whole && magnitude <= 0x7FFF_FFFF,
    )
}

/// GetDlgItemInt: the control's text read as a decimal integer ([`parse_int`]), whether it
/// translated into the caller's BOOL (when there is one); 0, untranslated, with the last error
/// for no control of that id.
///
/// # Safety
///
/// `translated` is the caller's BOOL or null, as for the platform's.
#[unsafe(export_name = "f2k_export_GetDlgItemInt")]
pub unsafe extern "system" fn get_dlg_item_int(
    dialog: usize,
    id: i32,
    translated: *mut u32,
    signed: u32,
) -> u32 {
    // SAFETY: the caller's BOOL, or null.
    let mut translated = unsafe { crate::Out::optional(translated) };
    if let Some(translated) = translated.as_mut() {
        translated.set(0);
    }
    let control = get_dlg_item(dialog, id);
    if control == 0 {
        return 0;
    }
    let mut units = [0u16; 64];
    // SAFETY: a buffer of this function's own, of its length.
    let length = unsafe { window::get_window_text_w(control, units.as_mut_ptr(), 64) }.max(0);
    let (value, ok) = parse_int(&units[..length as usize], signed != 0);
    if let Some(translated) = translated.as_mut() {
        translated.set(ok as u32);
    }
    value
}

/// CheckDlgButton: the control sent BM_SETCHECK with `check`; TRUE (whatever the control does with
/// it), or FALSE with the last error for no control of that id.
#[unsafe(export_name = "f2k_export_CheckDlgButton")]
pub extern "system" fn check_dlg_button(dialog: usize, id: i32, check: u32) -> u32 {
    match get_dlg_item(dialog, id) {
        0 => 0,
        control => {
            let _ = message::send(control, BM_SETCHECK, check, 0);
            1
        }
    }
}

/// IsDlgButtonChecked: the control's BM_GETCHECK answer (0 from a control that is no check box or
/// radio button); 0 with the last error for no control of that id.
#[unsafe(export_name = "f2k_export_IsDlgButtonChecked")]
pub extern "system" fn is_dlg_button_checked(dialog: usize, id: i32) -> u32 {
    match get_dlg_item(dialog, id) {
        0 => 0,
        control => message::send(control, BM_GETCHECK, 0, 0).unwrap_or(0) as u32,
    }
}

/// CheckRadioButton: every control of the dialog whose id is from `first` to `last` checked when
/// its id is `check`, unchecked otherwise (an id outside the range is left alone, and so is a
/// range whose first id is past its last); TRUE, or FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_CheckRadioButton")]
pub extern "system" fn check_radio_button(dialog: usize, first: i32, last: i32, check: i32) -> u32 {
    if answered(window::links(dialog)).is_none() {
        return 0;
    }
    for control in window::children(dialog) {
        let Ok(data) = window::window_data(control) else {
            continue;
        };
        let id = data.id as i32;
        if id >= first && id <= last {
            let _ = message::send(control, BM_SETCHECK, (id == check) as u32, 0);
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::dialog::testkit::*;

    /// GetDlgItemInt's readings, as the dialog capture's ints block shows them.
    #[test]
    fn integers_read_as_captured() {
        let cases: &[(&str, (u32, bool), (u32, bool))] = &[
            ("123", (123, true), (123, true)),
            ("-42", ((-42i32) as u32, true), (0, false)),
            ("+5", (0, false), (0, false)),
            ("  7", (7, true), (7, true)),
            ("7  ", (7, false), (7, false)),
            ("12abc", (12, false), (12, false)),
            ("abc", (0, false), (0, false)),
            ("", (0, false), (0, false)),
            ("2147483647", (2147483647, true), (2147483647, true)),
            ("2147483648", (0, false), (2147483648, true)),
            ("-2147483648", (0x8000_0000, false), (0, false)),
            ("4294967295", (0, false), (4294967295, true)),
            ("4294967296", (0, false), (0, false)),
            ("0x10", (0, false), (0, false)),
        ];
        for &(text, signed, unsigned) in cases {
            assert_eq!(parse_int(&wide(text), true), signed, "{text} signed");
            assert_eq!(parse_int(&wide(text), false), unsigned, "{text} unsigned");
        }
    }

    /// SetDlgItemInt's text, signed and unsigned.
    #[test]
    fn integers_format_in_decimal() {
        let text = |value: u32, signed: bool| {
            let mut out = [0u16; 12];
            format_int(value, signed, &mut out);
            String::from_utf16(&out[..rtl::cstr::nul_len(&out)]).unwrap()
        };
        assert_eq!(text(-42i32 as u32, true), "-42");
        assert_eq!(text(-42i32 as u32, false), "4294967254");
        assert_eq!(text(0, true), "0");
        assert_eq!(text(0x8000_0000, true), "-2147483648");
    }

    /// GetNextDlgTabItem and GetNextDlgGroupItem from no control: the first control forwards and
    /// NULL backwards; a window outside the dialog starts as no control does (the dialog2
    /// capture's `tabs` and `groups`). A handle naming no window is 1400.
    ///
    /// Pins: user32.GetNextDlgTabItem, user32.GetNextDlgGroupItem
    #[test]
    fn the_walk_exports_start_from_no_control() {
        let (dialog, controls) = crowded_dialog(3, WS_TABSTOP);
        let (outer, _) = nested_dialogs();
        for walk in [get_next_dlg_tab_item, get_next_dlg_group_item] {
            assert_eq!(walk(dialog, 0, 0), controls[0]);
            assert_eq!(walk(dialog, 0, 1), 0);
            assert_eq!(walk(dialog, dialog, 0), controls[0]);
            assert_eq!(walk(dialog, outer, 0), controls[0]);
            assert_eq!(walk(dialog, controls[0], 0), controls[1]);
            assert_eq!(walk(dialog, controls[0], 1), controls[2]);
            assert_eq!(walk(0, controls[0], 0), 0);
        }
        window::destroy_window(dialog);
        window::destroy_window(outer);
    }
}
