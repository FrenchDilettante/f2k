//! The dialog manager: dialogs made from DIALOG and DIALOGEX templates (CreateDialogParam,
//! CreateDialogIndirectParamW, DialogBoxParam and its modal loop, EndDialog), DefDlgProc, the
//! GetDlgItem family, the dialog base units (GetDialogBaseUnits, MapDialogRect) and
//! IsDialogMessage, as Windows 2000's user32 runs them, client-side, over its window calls.
//!
//! A template is read in its public layout ([`Reader`]): the DLGTEMPLATE or DLGTEMPLATEEX header
//! (styles, control count, rectangle in dialog units, menu, class, title and, with DS_SETFONT, the
//! font), then each DLGITEMTEMPLATE(EX) on a DWORD boundary (styles, rectangle, id, class, title,
//! creation data). A resource's template is its RT_DIALOG data; an indirect one the caller's
//! memory.
//!
//! A dialog is a window of the template's class, by default the dialog class (#32770, registered
//! in every process: [`crate::class::register_system_classes`]), whose procedure is DefDlgProcW,
//! or DefDlgProcA for a narrow caller's dialog. The window manager marks it a dialog
//! (NtUserSetWindowFNID); its DLGWINDOWEXTRA extra bytes hold the public DWL_MSGRESULT,
//! DWL_DLGPROC and DWL_USER, then the dialog manager's own (the focus control to restore,
//! EndDialog's result, the flags, the default button's id, the font and its base units).
//! DWL_DLGPROC reads and writes through GetWindowLong and SetWindowLong in the caller's form, as a
//! window procedure does ([`dialog_procedure`]).
//!
//! The base units are the dialog font's: the average width of the 52 letters A-Z and a-z, rounded
//! as the documentation's formula rounds it, and the font's height; with no font the system
//! font's, GetDialogBaseUnits'. A dialog unit is a quarter of the width unit and an eighth of the
//! height unit. A control's x, y, width and height each map on their own, as the dialog capture's
//! positions show Windows 2000's do.
//!
//! The window manager has no non-client area yet: a dialog's window rectangle is its client area,
//! the template's size mapped.

mod consts;
mod controls;
mod create;
mod defdlg;
mod items;
mod kept;
mod keyboard;
mod modal;
mod modeless;
mod state;
mod template;
#[cfg(test)]
mod testkit;
mod units;

pub use consts::*;
pub(crate) use controls::focus_by_keyboard;
// The button tests read the flag through this module.
#[cfg(test)]
pub(crate) use controls::FOCUS_BY_KEYBOARD;
pub use controls::{
    child_by_id,
    dialog_code,
    is_descendant,
    next_group_item,
    next_group_item_any,
    next_tab_item,
    set_dialog_focus,
};
pub use create::{create, Call, Request};
pub use defdlg::{def_dlg_proc_a, def_dlg_proc_w};
pub use items::{
    check_dlg_button,
    check_radio_button,
    get_dlg_ctrl_id,
    get_dlg_item,
    get_dlg_item_int,
    get_dlg_item_text_a,
    get_dlg_item_text_w,
    get_next_dlg_group_item,
    get_next_dlg_tab_item,
    is_dlg_button_checked,
    parse_int,
    send_dlg_item_message_a,
    send_dlg_item_message_w,
    set_dlg_item_int,
    set_dlg_item_text_a,
    set_dlg_item_text_w,
};
pub use keyboard::{
    is_dialog_message,
    is_dialog_message_a,
    is_dialog_message_alias,
    is_dialog_message_w,
};
pub use modal::{
    dialog_box_indirect_param_a,
    dialog_box_indirect_param_aorw,
    dialog_box_indirect_param_w,
    dialog_box_param_a,
    dialog_box_param_w,
    end_dialog,
    run_modal,
};
pub use modeless::{
    create_dialog_indirect_param_a,
    create_dialog_indirect_param_aorw,
    create_dialog_indirect_param_w,
    create_dialog_param_a,
    create_dialog_param_w,
};
pub use state::{dialog_procedure, is_dialog, set_dialog_procedure};
pub use template::{read_header, read_item, Face, Field, FontSpec, Header, Item, Reader};
pub use units::{get_dialog_base_units, map_dialog_rect, mul_div, units_in};
