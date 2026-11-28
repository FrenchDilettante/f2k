//! The ListBox's messages, styles, notifications and the other values it names.

/// The list box messages (winuser.h's LB_*).
pub const LB_ADDSTRING: u32 = 0x0180;
pub const LB_INSERTSTRING: u32 = 0x0181;
pub const LB_DELETESTRING: u32 = 0x0182;
pub const LB_SELITEMRANGEEX: u32 = 0x0183;
pub const LB_RESETCONTENT: u32 = 0x0184;
pub const LB_SETSEL: u32 = 0x0185;
pub const LB_SETCURSEL: u32 = 0x0186;
pub const LB_GETSEL: u32 = 0x0187;
pub const LB_GETCURSEL: u32 = 0x0188;
pub const LB_GETTEXT: u32 = 0x0189;
pub const LB_GETTEXTLEN: u32 = 0x018A;
pub const LB_GETCOUNT: u32 = 0x018B;
pub const LB_SELECTSTRING: u32 = 0x018C;
pub const LB_DIR: u32 = 0x018D;
pub const LB_GETTOPINDEX: u32 = 0x018E;
pub const LB_FINDSTRING: u32 = 0x018F;
pub const LB_GETSELCOUNT: u32 = 0x0190;
pub const LB_GETSELITEMS: u32 = 0x0191;
pub const LB_SETTABSTOPS: u32 = 0x0192;
pub const LB_GETHORIZONTALEXTENT: u32 = 0x0193;
pub const LB_SETHORIZONTALEXTENT: u32 = 0x0194;
pub const LB_SETCOLUMNWIDTH: u32 = 0x0195;
pub const LB_ADDFILE: u32 = 0x0196;
pub const LB_SETTOPINDEX: u32 = 0x0197;
pub const LB_GETITEMRECT: u32 = 0x0198;
pub const LB_GETITEMDATA: u32 = 0x0199;
pub const LB_SETITEMDATA: u32 = 0x019A;
pub const LB_SELITEMRANGE: u32 = 0x019B;
pub const LB_SETANCHORINDEX: u32 = 0x019C;
pub const LB_GETANCHORINDEX: u32 = 0x019D;
pub const LB_SETCARETINDEX: u32 = 0x019E;
pub const LB_GETCARETINDEX: u32 = 0x019F;
pub const LB_SETITEMHEIGHT: u32 = 0x01A0;
pub const LB_GETITEMHEIGHT: u32 = 0x01A1;
pub const LB_FINDSTRINGEXACT: u32 = 0x01A2;
pub const LB_SETLOCALE: u32 = 0x01A5;
pub const LB_GETLOCALE: u32 = 0x01A6;
pub const LB_SETCOUNT: u32 = 0x01A7;
pub const LB_INITSTORAGE: u32 = 0x01A8;
pub const LB_ITEMFROMPOINT: u32 = 0x01A9;
pub const LB_GETLISTBOXINFO: u32 = 0x01B2;
/// The list box messages' range: one not served answers LB_ERR, logged.
pub(super) const LB_FIRST: u32 = 0x0180;
pub(super) const LB_LAST: u32 = 0x01B2;

/// The list box styles (winuser.h's LBS_*).
pub const LBS_NOTIFY: u32 = 0x0001;
pub const LBS_SORT: u32 = 0x0002;
pub const LBS_NOREDRAW: u32 = 0x0004;
pub const LBS_MULTIPLESEL: u32 = 0x0008;
pub const LBS_OWNERDRAWFIXED: u32 = 0x0010;
pub const LBS_OWNERDRAWVARIABLE: u32 = 0x0020;
pub const LBS_HASSTRINGS: u32 = 0x0040;
pub const LBS_USETABSTOPS: u32 = 0x0080;
pub const LBS_NOINTEGRALHEIGHT: u32 = 0x0100;
pub const LBS_MULTICOLUMN: u32 = 0x0200;
pub const LBS_WANTKEYBOARDINPUT: u32 = 0x0400;
pub const LBS_EXTENDEDSEL: u32 = 0x0800;
pub const LBS_DISABLENOSCROLL: u32 = 0x1000;
pub const LBS_NODATA: u32 = 0x2000;
pub const LBS_NOSEL: u32 = 0x4000;
pub const LBS_COMBOBOX: u32 = 0x8000;

/// The notifications (winuser.h's LBN_*), the code in WM_COMMAND's wParam's high word.
pub const LBN_ERRSPACE: u32 = 0xFFFE;
pub const LBN_SELCHANGE: u32 = 1;
pub const LBN_DBLCLK: u32 = 2;
pub const LBN_SELCANCEL: u32 = 3;
pub const LBN_SETFOCUS: u32 = 4;
pub const LBN_KILLFOCUS: u32 = 5;

/// The answers (winuser.h's LB_OKAY, LB_ERR, LB_ERRSPACE).
pub(super) const LB_OKAY: i32 = 0;
pub(super) const LB_ERR: i32 = -1;
pub(super) const LB_ERRSPACE: i32 = -2;

/// The attributes LB_DIR and DlgDirList take (winuser.h's DDL_*).
pub const DDL_READWRITE: u32 = 0x0000;
pub const DDL_READONLY: u32 = 0x0001;
pub const DDL_HIDDEN: u32 = 0x0002;
pub const DDL_SYSTEM: u32 = 0x0004;
pub const DDL_DIRECTORY: u32 = 0x0010;
pub const DDL_ARCHIVE: u32 = 0x0020;
pub const DDL_POSTMSGS: u32 = 0x2000;
pub const DDL_DRIVES: u32 = 0x4000;
pub const DDL_EXCLUSIVE: u32 = 0x8000;
/// The file attributes a DDL_ value names (FILE_ATTRIBUTE_READONLY, HIDDEN, SYSTEM, ARCHIVE).
pub(super) const FILE_BITS: u32 = DDL_READONLY | DDL_HIDDEN | DDL_SYSTEM | DDL_ARCHIVE;
pub(super) const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;

/// The Win32 errors the list box's refusals leave that rtl does not name.
pub(super) const ERROR_LISTBOX_ID_NOT_FOUND: u32 = 1416;
pub(super) const ERROR_INVALID_LB_MESSAGE: u32 = 1432;
pub(super) const ERROR_SETCOUNT_ON_BAD_LB: u32 = 1433;
pub(super) const ERROR_LB_WITHOUT_TABSTOPS: u32 = 1434;

/// The owner-draw structures' values (winuser.h's ODT_, ODA_, ODS_).
pub(super) const ODT_LISTBOX: u32 = 2;
pub(super) const ODA_DRAWENTIRE: u32 = 0x0001;
pub(super) const ODA_SELECT: u32 = 0x0002;
pub(super) const ODA_FOCUS: u32 = 0x0004;
pub(super) const ODS_SELECTED: u32 = 0x0001;
pub(super) const ODS_DISABLED: u32 = 0x0004;
pub(super) const ODS_FOCUS: u32 = 0x0010;

/// The messages and keys rtl does not name.
pub(super) const WM_HSCROLL: u32 = 0x0114;
pub(super) const WM_VSCROLL: u32 = 0x0115;
pub(super) const VK_PRIOR: u32 = 0x21;
pub(super) const VK_NEXT: u32 = 0x22;
pub(super) const SB_LINEUP: u32 = 0;
pub(super) const SB_LINEDOWN: u32 = 1;
pub(super) const SB_PAGEUP: u32 = 2;
pub(super) const SB_PAGEDOWN: u32 = 3;
pub(super) const SB_THUMBPOSITION: u32 = 4;
pub(super) const SB_THUMBTRACK: u32 = 5;
pub(super) const SB_TOP: u32 = 6;
pub(super) const SB_BOTTOM: u32 = 7;
/// ExtTextOut's ETO_CLIPPED: the text cut to its rectangle.
pub(super) const ETO_CLIPPED: u32 = 0x0004;
/// CompareStringW's NORM_IGNORECASE.
pub(super) const NORM_IGNORECASE: u32 = 0x0001;

/// How far an item's text starts in from its rectangle's left.
pub(super) const TEXT_INDENT: i32 = 2;
/// The highest item LB_SETITEMHEIGHT takes.
pub(super) const MOST_HEIGHT: u32 = 255;
/// The items the block first holds, and its least growth.
pub(super) const GROW: usize = 16;

/// The extra bytes: Windows 2000's hold the LBIV's address (F2K's state is in
/// [`kept`](super::state::kept)).
pub const LISTBOX_EXTRA: i32 = 4;
