//! The ListBox control: the class user32 registers in every process
//! ([`crate::class::register_system_classes`]), its procedure in two forms ([`list_box_proc_w`],
//! [`list_box_proc_a`]) as Windows 2000's user32 runs it, and DlgDirListA/W, DlgDirSelectExA/W and
//! GetListBoxInfo.
//!
//! A list box's state is a fixed local block ([`State`](state::State), Windows 2000's LBIV),
//! found by its window in a process table ([`kept`](state::kept), over [`crate::records`]), as an
//! edit's is (the window can be gone before WM_NCDESTROY reaches the procedure). Its items are a
//! fixed local block of [`Item`](state::Item) records, grown as items come (LB_INITSTORAGE grows
//! it ahead); an item's text is a fixed block of its UTF-16 units, NUL-terminated (an ANSI list
//! box's too, converted where a narrow message reads or writes it). No step locks a block, so the
//! last error is left as it was (the listbox capture's err=- after each message that succeeds).
//!
//! The creation's style sets what it holds (a later SetWindowLong leaves it, as Windows 2000's
//! LBIV keeps it): strings (not owner-drawn, or LBS_HASSTRINGS); for an owner-drawn list box
//! without LBS_HASSTRINGS a value per item (LB_ADDSTRING's lParam, which LB_GETTEXT copies out as
//! four bytes); for LBS_NODATA nothing (LB_SETCOUNT). LBS_SORT orders LB_ADDSTRING's strings
//! (CompareStringW in the list box's locale, ignoring case, as Windows 2000's Compare: of two
//! strings equal as far as the shorter goes, the shorter first), an owner-drawn list box's values
//! through WM_COMPAREITEM; LB_INSERTSTRING never sorts. As the listbox capture shows Windows
//! 2000's:
//!
//! - an index past the items is LB_ERR with ERROR_INVALID_INDEX for LB_INSERTSTRING (whose -1 is
//!   the end), LB_DELETESTRING, LB_GETTEXT, LB_GETTEXTLEN, LB_GETITEMDATA, LB_SETITEMDATA,
//!   LB_SETTOPINDEX and LB_GETITEMRECT; for LB_SETCURSEL LB_ERR with no error, the selection kept
//!   (-1 clears it and answers LB_ERR too); for LB_GETSEL LB_ERR with no error;
//! - LB_FINDSTRING finds the first item from the one after wParam's, round the end, whose text
//!   starts with lParam's (ignoring case), LB_FINDSTRINGEXACT the one whose text is lParam's;
//!   LB_SELECTSTRING selects LB_FINDSTRING's item; without strings the item whose value is lParam;
//! - LB_SETITEMDATA answers TRUE; LB_RESETCONTENT and LB_SETITEMHEIGHT 0; LB_DELETESTRING the items
//!   left;
//! - LB_GETITEMHEIGHT, items all one height, answers it whatever the index: the font's (the System
//!   font's with none), or for LBS_OWNERDRAWFIXED the parent's WM_MEASUREITEM answer, sent once at
//!   creation (itemHeight the font's); LBS_OWNERDRAWVARIABLE sends WM_MEASUREITEM per item taken
//!   and keeps each height; LB_SETITEMHEIGHT refuses a height past 255 (LB_ERR,
//!   ERROR_INVALID_PARAMETER);
//! - LB_GETITEMRECT answers whether the item shows, its rectangle filled either way (negative above
//!   the top index);
//! - a single-selection list box answers LB_ERR to LB_SETSEL (ERROR_INVALID_PARAMETER),
//!   LB_SELITEMRANGE (ERROR_INVALID_INDEX), LB_SELITEMRANGEEX (ERROR_INVALID_LB_MESSAGE),
//!   LB_GETSELCOUNT and LB_GETSELITEMS (no error); a multiple-selection one (LBS_MULTIPLESEL or
//!   LBS_EXTENDEDSEL) LB_ERR to LB_SETCURSEL, its LB_GETCURSEL the caret's item; LB_SETSEL of -1
//!   sets every item and leaves the caret, of an item moves the caret there, past the items LB_ERR
//!   with ERROR_INVALID_PARAMETER; LB_SELITEMRANGEEX with its first index past its last deselects;
//! - WM_DELETEITEM goes to the parent for each LB_DELETESTRING (any kind: its value), and for each
//!   item of an owner-drawn list box that LB_RESETCONTENT or the destruction removes (the last
//!   first);
//! - nothing a message changes is notified: LBN_SELCHANGE (with LBS_NOTIFY) follows the keys and
//!   the mouse alone, LBN_DBLCLK a double click; LBN_SETFOCUS and LBN_KILLFOCUS go whatever the
//!   style;
//! - an owner-drawn list box paints with WM_DRAWITEM (ODA_DRAWENTIRE) for each item shown; a
//!   selection a message changes is drawn at once, ODA_SELECT for the item left and the one
//!   selected; LB_DELETESTRING redraws from the item removed;
//! - LB_DIR lists the files its pattern finds (with DDL_DIRECTORY then the directories, "[name]";
//!   with DDL_DRIVES the drives, "[-x-]"), answering the last one's index and leaving
//!   FindNextFileW's ERROR_NO_MORE_FILES; a pattern that finds nothing is LB_ERR with
//!   FindFirstFileW's error; LB_INITSTORAGE grows the items' block ahead (answering the items it
//!   holds), LB_ERRSPACE with ERROR_NOT_ENOUGH_MEMORY when it cannot;
//! - LB_GETLISTBOXINFO answers the items per column of an LBS_MULTICOLUMN list box, else 0;
//! - WM_GETDLGCODE is DLGC_WANTARROWS | DLGC_WANTCHARS.
//!
//! The keys: the arrows step the caret (Left and Right as Up and Down, but a column in an
//! LBS_MULTICOLUMN list box), PgUp and PgDn a page less an item, Home and End to the ends, the list
//! scrolled to show the caret; a single-selection list box with no selection takes the caret's
//! item for the first arrow. The selection follows the caret but in LBS_MULTIPLESEL, where Space
//! toggles the caret's item (LBS_EXTENDEDSEL: Shift extends from the anchor, Ctrl moves the caret
//! alone, Ctrl+Space toggles); LBN_SELCHANGE follows each change. A character selects the next
//! item (round the end) whose text starts with it. LBS_WANTKEYBOARDINPUT asks the parent first
//! (WM_VKEYTOITEM, WM_CHARTOITEM: -2 done, -1 the list box's own handling, an index the item to go
//! to). The mouse: a press takes the focus and the capture and selects the item under it (Shift and
//! Ctrl as the keys for LBS_EXTENDEDSEL), a move under the capture follows, the release lets the
//! capture go; a double click is LBN_DBLCLK.
//!
//! WM_PAINT: the background in the brush the parent's WM_CTLCOLORLISTBOX answers, each item's text
//! two pixels in (WM_SETFONT's font or the System font), a selected item in COLOR_HIGHLIGHT and
//! COLOR_HIGHLIGHTTEXT, disabled text in COLOR_GRAYTEXT, the caret's item framed with DrawFocusRect
//! while focused. WS_VSCROLL (WS_HSCROLL for LBS_MULTICOLUMN) is its own scroll bar, set to the
//! items and shown only when they do not all show (LBS_DISABLENOSCROLL: disabled instead);
//! WM_VSCROLL, WM_HSCROLL and WM_MOUSEWHEEL scroll. Without LBS_NOINTEGRALHEIGHT a list box whose
//! items are one height is cut to show whole items.
//!
//! A combo box's list (LBS_COMBOBOX, the ComboLBox class: [`crate::combobox`]) sends its
//! notifications and owner-draw messages to its combo box, which its creation's lpCreateParams
//! names (or [`set_owner`]); its WS_BORDER stays a border. Logged once, not served: LB_SETTABSTOPS'
//! own stops (LBS_USETABSTOPS expands tabs at the default stops), LB_SETHORIZONTALEXTENT's
//! sideways scroll, a drag past the list's edge (no autoscroll).

mod consts;
mod content;
mod dir;
mod dlgdir;
mod draw;
mod geometry;
mod input;
mod items;
mod lifecycle;
mod owner;
mod selection;
mod state;
mod wndproc;

pub use consts::*;
pub use dlgdir::{
    dlg_dir_list_a,
    dlg_dir_list_w,
    dlg_dir_list_with_a,
    dlg_dir_list_with_w,
    dlg_dir_select_ex_a,
    dlg_dir_select_ex_w,
    dlg_dir_select_with_a,
    dlg_dir_select_with_w,
    get_list_box_info,
    DirMessages,
    COMBO_DIR_MESSAGES,
    LIST_DIR_MESSAGES,
};
pub use state::{holds_strings, is_list_box, owner_of, set_owner};
pub use wndproc::{list_box_proc_a, list_box_proc_w, list_box_procedure};
