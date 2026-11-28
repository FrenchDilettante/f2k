//! Modal dialogs: the modal loop, DialogBoxParam, DialogBoxIndirectParam and EndDialog.

use rtl::user::*;
use rtl::window::{SW_SHOWNORMAL, WINDOW_DIALOG};
use rtl::winerror::ERROR_WINDOW_NOT_DIALOG;

use super::modeless::{create_indirect, indirect_request, template_resource, DLG_ISANSI};
use super::state::{change_flags, read_long, read_word, write_long, ENDED, FLAGS, RESULT};
use super::*;
use crate::imports::{self, ResourceName};
use crate::procedure::Procedure;
use crate::{answered, failed, focus, message, window};

/// The modal loop over `dialog`, `owner` disabled meanwhile: the thread's messages go to
/// IsDialogMessage (the others translated and dispatched) until EndDialog; the dialog shows the
/// first time the queue is empty (so a command it posted itself in WM_INITDIALOG arrives before it
/// shows, as in the dialog capture). WM_QUIT ends the loop and is posted again for the caller's
/// loop. The dialog is then destroyed; the answer is EndDialog's result.
pub fn run_modal(dialog: usize, owner: usize) -> i32 {
    let disabled = owner != 0 && focus::is_window_enabled(owner) != 0;
    if disabled {
        focus::enable_window(owner, 0);
    }
    let mut shown = false;
    let mut msg = Msg::default();
    while window::is_window_alive(dialog) && read_word(dialog, FLAGS) & ENDED == 0 {
        if !shown && !message::queue_holds_message() {
            shown = true;
            window::show_window(dialog, SW_SHOWNORMAL);
            continue;
        }
        match message::next_message(&mut msg) {
            Some(true) => {}
            Some(false) => {
                message::post_quit_message(msg.wparam as i32);
                break;
            }
            None => break,
        }
        if !is_dialog_message(dialog, &msg, false) {
            message::translate(&msg);
            message::dispatch(&msg, false);
        }
    }
    let result = read_long(dialog, RESULT) as i32;
    if disabled {
        focus::enable_window(owner, 1);
    }
    window::destroy_window(dialog);
    result
}

/// A modal dialog made from the resource `name` and run: EndDialog's result, or -1 with the last
/// error when it could not be made.
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
unsafe fn modal_from_resource(name: ResourceName, request: Request) -> i32 {
    // SAFETY: the caller's contract.
    let Some(data) = (unsafe { template_resource(request.instance, name) }) else {
        return -1;
    };
    let read = |at: usize| data.get(at).copied();
    let mut reader = Reader::new(&read, data.as_ptr() as usize);
    match create(&mut reader, request, false) {
        Some(dialog) => run_modal(dialog, request.owner),
        None => -1,
    }
}

/// DialogBoxParamW: the modal dialog the module's template resource `name` describes, run until
/// EndDialog: its result, or -1 with the last error when it could not be made.
///
/// # Safety
///
/// `name` is a resource number or a NUL-terminated UTF-16 string, as for the platform's.
#[unsafe(export_name = "f2k_export_DialogBoxParamW")]
pub unsafe extern "system" fn dialog_box_param_w(
    instance: usize,
    name: *const u16,
    owner: usize,
    proc: usize,
    param: i32,
) -> i32 {
    let request = Request {
        instance,
        owner,
        proc: Procedure {
            address: proc as u32,
            ansi: false,
        },
        param,
        ansi: false,
        call: Call::of(
            &crate::spec::DialogBoxParamW,
            instance,
            name as usize,
            owner,
            proc,
            param,
        ),
    };
    // SAFETY: the caller's contract.
    unsafe { modal_from_resource(ResourceName::Wide(name as usize), request) }
}

/// DialogBoxParamA: DialogBoxParamW's, the name an ANSI string or a number, the dialog and its
/// procedure the narrow caller's.
///
/// # Safety
///
/// As DialogBoxParamW's, the string ANSI.
#[unsafe(export_name = "f2k_export_DialogBoxParamA")]
pub unsafe extern "system" fn dialog_box_param_a(
    instance: usize,
    name: *const u8,
    owner: usize,
    proc: usize,
    param: i32,
) -> i32 {
    let request = Request {
        instance,
        owner,
        proc: Procedure {
            address: proc as u32,
            ansi: true,
        },
        param,
        ansi: true,
        call: Call::of(
            &crate::spec::DialogBoxParamA,
            instance,
            name as usize,
            owner,
            proc,
            param,
        ),
    };
    // SAFETY: the caller's contract.
    unsafe { modal_from_resource(ResourceName::Narrow(name as usize), request) }
}

/// A modal dialog made from the template in the caller's memory and run: EndDialog's result, or
/// -1 with the last error when it could not be made.
///
/// # Safety
///
/// `template` is a DLGTEMPLATE or DLGTEMPLATEEX the call may read whole, DWORD-aligned.
unsafe fn modal_indirect(template: *const u8, request: Request) -> i32 {
    // SAFETY: the caller's contract.
    match unsafe { create_indirect(template, request, false) } {
        Some(dialog) => run_modal(dialog, request.owner),
        None => -1,
    }
}

/// DialogBoxIndirectParamW: the modal dialog the template in the caller's memory describes, run
/// until EndDialog: its result, or -1 with the last error when it could not be made.
///
/// # Safety
///
/// `template` is a DLGTEMPLATE or DLGTEMPLATEEX the call may read whole, DWORD-aligned, as for the
/// platform's.
#[unsafe(export_name = "f2k_export_DialogBoxIndirectParamW")]
pub unsafe extern "system" fn dialog_box_indirect_param_w(
    instance: usize,
    template: *const u8,
    owner: usize,
    proc: usize,
    param: i32,
) -> i32 {
    let request = indirect_request(
        &crate::spec::DialogBoxIndirectParamW,
        instance,
        template as usize,
        owner,
        proc,
        param,
        false,
    );
    // SAFETY: the caller's contract.
    unsafe { modal_indirect(template, request) }
}

/// DialogBoxIndirectParamA: DialogBoxIndirectParamW's, the dialog and its procedure the narrow
/// caller's.
///
/// # Safety
///
/// As DialogBoxIndirectParamW's.
#[unsafe(export_name = "f2k_export_DialogBoxIndirectParamA")]
pub unsafe extern "system" fn dialog_box_indirect_param_a(
    instance: usize,
    template: *const u8,
    owner: usize,
    proc: usize,
    param: i32,
) -> i32 {
    let request = indirect_request(
        &crate::spec::DialogBoxIndirectParamA,
        instance,
        template as usize,
        owner,
        proc,
        param,
        true,
    );
    // SAFETY: the caller's contract.
    unsafe { modal_indirect(template, request) }
}

/// DialogBoxIndirectParamAorW: the two forms' common entry, undocumented: the narrow form's for
/// DLG_ISANSI in `flags`, the wide form's otherwise.
///
/// # Safety
///
/// As DialogBoxIndirectParamW's.
#[unsafe(export_name = "f2k_export_DialogBoxIndirectParamAorW")]
pub unsafe extern "system" fn dialog_box_indirect_param_aorw(
    instance: usize,
    template: *const u8,
    owner: usize,
    proc: usize,
    param: i32,
    flags: u32,
) -> i32 {
    let request = indirect_request(
        &crate::spec::DialogBoxIndirectParamAorW,
        instance,
        template as usize,
        owner,
        proc,
        param,
        flags & DLG_ISANSI != 0,
    );
    // SAFETY: the caller's contract.
    unsafe { modal_indirect(template, request) }
}

/// EndDialog: the dialog's end asked for, `result` its DialogBox's answer; the modal loop ends
/// once the current message returns (a posted WM_NULL wakes a waiting loop). TRUE, or FALSE with
/// 1400 for a handle naming no window, 1420 for a window that is no dialog.
#[unsafe(export_name = "f2k_export_EndDialog")]
pub extern "system" fn end_dialog(dialog: usize, result: i32) -> u32 {
    let Some(data) = answered(window::window_data(dialog)) else {
        return 0;
    };
    if data.flags & WINDOW_DIALOG == 0 {
        return failed(ERROR_WINDOW_NOT_DIALOG).unwrap_or(0);
    }
    write_long(dialog, RESULT, result as u32);
    change_flags(dialog, ENDED, 0);
    let _ = imports::post_message(dialog, WM_NULL, 0, 0);
    1
}
