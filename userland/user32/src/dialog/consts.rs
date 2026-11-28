//! The dialog manager's public numbers (winuser.h).

use rtl::user::WM_USER;

/// The dialog's extra bytes: DWL_MSGRESULT, DWL_DLGPROC and DWL_USER, and the dialog manager's.
pub const DWL_MSGRESULT: i32 = 0;
pub const DWL_DLGPROC: i32 = 4;
pub const DWL_USER: i32 = 8;
pub const DLGWINDOWEXTRA: i32 = 30;

pub const DM_GETDEFID: u32 = WM_USER;
pub const DM_SETDEFID: u32 = WM_USER + 1;
pub const DM_REPOSITION: u32 = WM_USER + 2;

/// DM_GETDEFID's high word when the dialog has a default button.
pub const DC_HASDEFID: u32 = 0x534B;

/// WM_GETDLGCODE's answers: what a control wants of the keyboard and what kind of control it is.
pub const DLGC_WANTARROWS: u32 = 0x0001;
pub const DLGC_WANTTAB: u32 = 0x0002;
pub const DLGC_WANTALLKEYS: u32 = 0x0004;
pub const DLGC_HASSETSEL: u32 = 0x0008;
pub const DLGC_WANTMESSAGE: u32 = 0x0004;
pub const DLGC_DEFPUSHBUTTON: u32 = 0x0010;
pub const DLGC_UNDEFPUSHBUTTON: u32 = 0x0020;
pub const DLGC_RADIOBUTTON: u32 = 0x0040;
pub const DLGC_WANTCHARS: u32 = 0x0080;
pub const DLGC_STATIC: u32 = 0x0100;
pub const DLGC_BUTTON: u32 = 0x2000;

/// A button's notification of a click (WM_COMMAND's high word).
pub const BN_CLICKED: u32 = 0;

/// The dialog box command ids.
pub const IDOK: u32 = 1;
pub const IDCANCEL: u32 = 2;

/// The dialog styles (winuser.h's DS_*).
pub const DS_ABSALIGN: u32 = 0x0001;
pub const DS_SYSMODAL: u32 = 0x0002;
pub const DS_3DLOOK: u32 = 0x0004;
pub const DS_FIXEDSYS: u32 = 0x0008;
pub const DS_NOFAILCREATE: u32 = 0x0010;
pub const DS_SETFONT: u32 = 0x0040;
pub const DS_MODALFRAME: u32 = 0x0080;
pub const DS_CONTROL: u32 = 0x0400;
pub const DS_CENTER: u32 = 0x0800;
pub const DS_CENTERMOUSE: u32 = 0x1000;
pub const DS_CONTEXTHELP: u32 = 0x2000;
