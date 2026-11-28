//! The procedure: the LB_* messages and the window messages.

use rtl::edge::OutBuf;
use rtl::gdi::Rect;
use rtl::user::{
    WM_CAPTURECHANGED,
    WM_CHAR,
    WM_CREATE,
    WM_ENABLE,
    WM_ERASEBKGND,
    WM_GETDLGCODE,
    WM_GETFONT,
    WM_KEYDOWN,
    WM_KILLFOCUS,
    WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN,
    WM_LBUTTONUP,
    WM_MOUSEMOVE,
    WM_MOUSEWHEEL,
    WM_NCCREATE,
    WM_NCDESTROY,
    WM_PAINT,
    WM_SETFOCUS,
    WM_SETFONT,
    WM_SETREDRAW,
    WM_SIZE,
};
use rtl::winerror::{ERROR_INVALID_INDEX, ERROR_INVALID_PARAMETER};

use super::consts::{
    ERROR_INVALID_LB_MESSAGE,
    ERROR_LB_WITHOUT_TABSTOPS,
    ERROR_SETCOUNT_ON_BAD_LB,
    LBN_ERRSPACE,
    LBN_KILLFOCUS,
    LBN_SETFOCUS,
    LBS_USETABSTOPS,
    LB_ADDFILE,
    LB_ADDSTRING,
    LB_DELETESTRING,
    LB_DIR,
    LB_ERR,
    LB_ERRSPACE,
    LB_FINDSTRING,
    LB_FINDSTRINGEXACT,
    LB_FIRST,
    LB_GETANCHORINDEX,
    LB_GETCARETINDEX,
    LB_GETCOUNT,
    LB_GETCURSEL,
    LB_GETHORIZONTALEXTENT,
    LB_GETITEMDATA,
    LB_GETITEMHEIGHT,
    LB_GETITEMRECT,
    LB_GETLISTBOXINFO,
    LB_GETLOCALE,
    LB_GETSEL,
    LB_GETSELCOUNT,
    LB_GETSELITEMS,
    LB_GETTEXT,
    LB_GETTEXTLEN,
    LB_GETTOPINDEX,
    LB_INITSTORAGE,
    LB_INSERTSTRING,
    LB_ITEMFROMPOINT,
    LB_LAST,
    LB_OKAY,
    LB_RESETCONTENT,
    LB_SELECTSTRING,
    LB_SELITEMRANGE,
    LB_SELITEMRANGEEX,
    LB_SETANCHORINDEX,
    LB_SETCARETINDEX,
    LB_SETCOLUMNWIDTH,
    LB_SETCOUNT,
    LB_SETCURSEL,
    LB_SETHORIZONTALEXTENT,
    LB_SETITEMDATA,
    LB_SETITEMHEIGHT,
    LB_SETLOCALE,
    LB_SETSEL,
    LB_SETTABSTOPS,
    LB_SETTOPINDEX,
    MOST_HEIGHT,
    ODA_FOCUS,
    WM_HSCROLL,
    WM_VSCROLL,
};
use super::content::{delete, find, insert, remove_all};
use super::dir::dir;
use super::draw::{draw_marks, invalidate, is_selected, paint, Marks};
use super::geometry::{
    client,
    font_height,
    item_at,
    item_rect,
    most_top,
    per_column,
    set_top,
    update_scroll,
};
use super::input::{drag, key, press, release, scroll, typed};
use super::items::{capacity, item, put_item, put_text, reserve, with_item_text, with_param_text};
use super::lifecycle::{average_width, create, created, destroy, fit_whole_items};
use super::owner::notify;
use super::selection::{move_caret, select_one, select_range, selected_items};
use super::state::{
    fixed,
    load,
    store,
    unserved,
    Item,
    OwnerDraw,
    CAPTURED,
    DOUBLE,
    FOCUSED,
    NO_REDRAW,
};
use crate::dialog::{DLGC_WANTARROWS, DLGC_WANTCHARS};
use crate::imports;
use crate::{message, procedure};

/// LB_SETITEMHEIGHT: the items' height (LBS_OWNERDRAWVARIABLE: the item `index`'s) set.
fn set_item_height(window: usize, index: u32, height: u32) -> i32 {
    let Some(mut s) = load(window) else {
        return LB_ERR;
    };
    if height > MOST_HEIGHT {
        imports::set_last_error(ERROR_INVALID_PARAMETER);
        return LB_ERR;
    }
    if s.owner_draw() == OwnerDraw::Variable {
        let Some(mut value) = item(&s, index) else {
            imports::set_last_error(ERROR_INVALID_INDEX);
            return LB_ERR;
        };
        value.height = height;
        put_item(&s, index, value);
    } else {
        s.item_height = height;
        store(window, &s);
        fit_whole_items(window);
    }
    if let Some(mut s) = load(window) {
        s.top = s.top.min(most_top(window, &s));
        store(window, &s);
    }
    invalidate(window);
    update_scroll(window);
    LB_OKAY
}

/// LB_GETITEMRECT: the item's rectangle into the caller's RECT; whether it shows.
fn get_item_rect(window: usize, index: u32, buffer: i32) -> i32 {
    let Some(s) = load(window) else {
        return LB_ERR;
    };
    if index >= s.count && !(index == 0 && s.count == 0) {
        imports::set_last_error(ERROR_INVALID_INDEX);
        return LB_ERR;
    }
    let rect = item_rect(window, &s, index);
    if buffer != 0 {
        // SAFETY: LB_GETITEMRECT's lParam as its sender hands it over: a RECT.
        let mut out = unsafe { OutBuf::new(buffer as usize as *mut Rect, 1) };
        out.set(0, rect);
    }
    (!rect.intersect(client(window)).is_empty()) as i32
}

/// LB_GETTEXT: the item's text into the caller's buffer (without strings its value, four bytes):
/// its length.
fn get_text(window: usize, index: u32, buffer: i32, ansi: bool) -> i32 {
    let Some(s) = load(window) else {
        return LB_ERR;
    };
    let Some(value) = item(&s, index) else {
        imports::set_last_error(ERROR_INVALID_INDEX);
        return LB_ERR;
    };
    if !s.has_strings() {
        if buffer != 0 {
            // SAFETY: LB_GETTEXT's lParam as its sender hands it over: room for a DWORD.
            let mut out = unsafe { OutBuf::new(buffer as usize as *mut u8, 4) };
            out.put(&(value.data as u32).to_le_bytes());
        }
        return 4;
    }
    with_item_text(&value, |units| put_text(buffer, ansi, units))
}

/// LB_GETTEXTLEN: the item's text's length (in bytes for a narrow caller); four for a value.
fn get_text_length(window: usize, index: u32, ansi: bool) -> i32 {
    let Some(s) = load(window) else {
        return LB_ERR;
    };
    let Some(value) = item(&s, index) else {
        imports::set_last_error(ERROR_INVALID_INDEX);
        return LB_ERR;
    };
    if !s.has_strings() {
        return 4;
    }
    with_item_text(&value, |units| {
        if ansi {
            procedure::narrow_length(units) as i32
        } else {
            units.len() as i32
        }
    })
}

/// The list box messages (LB_*): see the module notes.
fn list_message(window: usize, message: u32, wparam: u32, lparam: i32, ansi: bool) -> i32 {
    let Some(s) = load(window) else {
        return LB_ERR;
    };
    match message {
        LB_ADDSTRING | LB_ADDFILE => {
            if s.has_strings() {
                with_param_text(lparam, ansi, |text| insert(window, None, text, lparam))
                    .unwrap_or(LB_ERRSPACE)
            } else {
                insert(window, None, &[], lparam)
            }
        }
        LB_INSERTSTRING => {
            let at = Some(wparam as i32);
            if s.has_strings() {
                with_param_text(lparam, ansi, |text| insert(window, at, text, lparam))
                    .unwrap_or(LB_ERRSPACE)
            } else {
                insert(window, at, &[], lparam)
            }
        }
        LB_DELETESTRING => delete(window, wparam),
        LB_RESETCONTENT => {
            remove_all(window);
            invalidate(window);
            update_scroll(window);
            LB_OKAY
        }
        LB_GETCOUNT => s.count as i32,
        LB_GETTEXT => get_text(window, wparam, lparam, ansi),
        LB_GETTEXTLEN => get_text_length(window, wparam, ansi),
        LB_GETITEMDATA => match item(&s, wparam) {
            Some(value) => value.data as i32,
            None => {
                imports::set_last_error(ERROR_INVALID_INDEX);
                LB_ERR
            }
        },
        LB_SETITEMDATA => match item(&s, wparam) {
            Some(mut value) if !s.no_data() => {
                value.data = lparam as u32 as usize;
                put_item(&s, wparam, value);
                1
            }
            _ => {
                imports::set_last_error(ERROR_INVALID_INDEX);
                LB_ERR
            }
        },
        LB_FINDSTRING | LB_FINDSTRINGEXACT => {
            let exact = message == LB_FINDSTRINGEXACT;
            if s.has_strings() {
                with_param_text(lparam, ansi, |text| {
                    find(window, wparam as i32, text, lparam, exact)
                })
                .unwrap_or(LB_ERR)
            } else {
                find(window, wparam as i32, &[], lparam, exact)
            }
        }
        LB_SELECTSTRING => {
            let found = if s.has_strings() {
                with_param_text(lparam, ansi, |text| {
                    find(window, wparam as i32, text, lparam, false)
                })
                .unwrap_or(LB_ERR)
            } else {
                find(window, wparam as i32, &[], lparam, false)
            };
            if found >= 0 {
                if s.single() {
                    select_one(window, found);
                } else {
                    move_caret(window, found as u32, false);
                    select_range(window, found as u32, found as u32, true);
                }
            }
            found
        }
        LB_GETCURSEL => {
            if s.single() {
                s.selection
            } else {
                s.caret
            }
        }
        LB_SETCURSEL => {
            let index = wparam as i32;
            if !s.single() || index < -1 || (index >= 0 && index as u32 >= s.count) {
                return LB_ERR;
            }
            select_one(window, index);
            if index < 0 {
                LB_ERR
            } else {
                index
            }
        }
        LB_GETSEL => {
            if wparam >= s.count {
                LB_ERR
            } else {
                is_selected(&s, wparam) as i32
            }
        }
        LB_SETSEL => {
            let index = lparam;
            if s.single() || (index != -1 && (index < 0 || index as u32 >= s.count)) {
                imports::set_last_error(ERROR_INVALID_PARAMETER);
                return LB_ERR;
            }
            let on = wparam != 0;
            if index == -1 {
                if s.count > 0 {
                    select_range(window, 0, s.count - 1, on);
                }
            } else {
                select_range(window, index as u32, index as u32, on);
                if let Some(mut s) = load(window) {
                    s.anchor = index;
                    store(window, &s);
                }
                move_caret(window, index as u32, true);
            }
            LB_OKAY
        }
        LB_SELITEMRANGE => {
            if s.single() {
                imports::set_last_error(ERROR_INVALID_INDEX);
                return LB_ERR;
            }
            let (first, last) = (lparam as u32 & 0xFFFF, (lparam as u32) >> 16);
            let (low, high) = (first.min(last), first.max(last));
            if low < s.count {
                select_range(window, low, high, wparam != 0);
            }
            LB_OKAY
        }
        LB_SELITEMRANGEEX => {
            if s.single() {
                imports::set_last_error(ERROR_INVALID_LB_MESSAGE);
                return LB_ERR;
            }
            let (first, last) = (wparam, lparam as u32);
            if first <= last {
                if first < s.count {
                    select_range(window, first, last, true);
                }
            } else if last < s.count {
                select_range(window, last, first, false);
            }
            LB_OKAY
        }
        LB_GETSELCOUNT => {
            if s.single() {
                return LB_ERR;
            }
            (0..s.count).filter(|&index| is_selected(&s, index)).count() as i32
        }
        LB_GETSELITEMS => {
            if s.single() {
                return LB_ERR;
            }
            selected_items(&s, wparam, lparam)
        }
        LB_GETCARETINDEX => s.caret,
        LB_SETCARETINDEX => {
            if wparam >= s.count {
                imports::set_last_error(ERROR_INVALID_INDEX);
                return LB_ERR;
            }
            move_caret(window, wparam, lparam != 0);
            LB_OKAY
        }
        LB_GETANCHORINDEX => s.anchor,
        LB_SETANCHORINDEX => {
            if wparam >= s.count {
                imports::set_last_error(ERROR_INVALID_INDEX);
                return LB_ERR;
            }
            let mut s = s;
            s.anchor = wparam as i32;
            store(window, &s);
            LB_OKAY
        }
        LB_GETTOPINDEX => s.top as i32,
        LB_SETTOPINDEX => {
            if wparam >= s.count && !(wparam == 0 && s.count == 0) {
                imports::set_last_error(ERROR_INVALID_INDEX);
                return LB_ERR;
            }
            set_top(window, wparam);
            LB_OKAY
        }
        LB_GETITEMHEIGHT => {
            if s.owner_draw() == OwnerDraw::Variable {
                match item(&s, wparam) {
                    Some(value) => value.height as i32,
                    None if s.count == 0 => s.item_height as i32,
                    None => {
                        imports::set_last_error(ERROR_INVALID_INDEX);
                        LB_ERR
                    }
                }
            } else {
                s.item_height as i32
            }
        }
        LB_SETITEMHEIGHT => set_item_height(window, wparam, lparam as u32 & 0xFFFF),
        LB_GETITEMRECT => get_item_rect(window, wparam, lparam),
        LB_ITEMFROMPOINT => {
            let (x, y) = (lparam as i16 as i32, (lparam >> 16) as i16 as i32);
            let (index, outside) = item_at(window, &s, x, y);
            (index & 0xFFFF | u32::from(outside) << 16) as i32
        }
        LB_GETLISTBOXINFO => {
            if s.multicolumn() {
                per_column(window, &s) as i32
            } else {
                0
            }
        }
        LB_INITSTORAGE => {
            let mut s = s;
            if !reserve(&mut s, wparam as usize) {
                return LB_ERRSPACE;
            }
            store(window, &s);
            capacity(&s) as i32
        }
        LB_SETCOUNT => {
            if !s.no_data() {
                imports::set_last_error(ERROR_SETCOUNT_ON_BAD_LB);
                return LB_ERR;
            }
            let mut s = s;
            let more = wparam.saturating_sub(s.count) as usize;
            if more > 0 && !reserve(&mut s, more) {
                notify(window, LBN_ERRSPACE);
                return LB_ERRSPACE;
            }
            if let Some(mut items) = fixed::<Item>(s.items) {
                let slots = items.as_mut_slice();
                let end = (wparam as usize).min(slots.len());
                slots[end.min(s.count as usize)..s.count as usize].fill(Item::default());
            }
            s.count = wparam;
            s.selection = s.selection.min(wparam as i32 - 1);
            s.caret = s.caret.min((wparam as i32 - 1).max(0));
            s.top = s.top.min(most_top(window, &s));
            store(window, &s);
            invalidate(window);
            update_scroll(window);
            LB_OKAY
        }
        LB_GETLOCALE => s.locale as i32,
        LB_SETLOCALE => {
            let mut s = s;
            let old = s.locale;
            s.locale = wparam;
            store(window, &s);
            old as i32
        }
        LB_SETCOLUMNWIDTH => {
            let mut s = s;
            s.column_width = wparam;
            store(window, &s);
            invalidate(window);
            update_scroll(window);
            LB_OKAY
        }
        LB_GETHORIZONTALEXTENT => s.extent as i32,
        LB_SETHORIZONTALEXTENT => {
            let mut s = s;
            s.extent = wparam;
            store(window, &s);
            unserved(
                message,
                "LB_SETHORIZONTALEXTENT's sideways scroll is not yet served: the extent is kept",
                (window, message, wparam, lparam),
            );
            LB_OKAY
        }
        LB_SETTABSTOPS => {
            if s.style & LBS_USETABSTOPS == 0 {
                imports::set_last_error(ERROR_LB_WITHOUT_TABSTOPS);
                return 0;
            }
            if wparam != 0 {
                unserved(
                    message,
                    "LB_SETTABSTOPS' own stops are not yet served: tabs expand at the default stops",
                    (window, message, wparam, lparam),
                );
            }
            1
        }
        LB_DIR => with_param_text(lparam, ansi, |spec| dir(window, wparam, spec)).unwrap_or(LB_ERR),
        _ => {
            unserved(
                message,
                "a list box message not yet served answers LB_ERR",
                (window, message, wparam, lparam),
            );
            LB_ERR
        }
    }
}

/// The list box's procedure, narrow (`ansi`) or wide (the ComboLBox class's too, for what it does
/// not take itself).
pub fn list_box_procedure(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    ansi: bool,
) -> i32 {
    match message {
        WM_NCCREATE => {
            if !create(window, lparam) {
                return 0;
            }
            return message::default_procedure(window, message, wparam, lparam, ansi);
        }
        WM_NCDESTROY => {
            destroy(window);
            return message::default_procedure(window, message, wparam, lparam, ansi);
        }
        _ => {}
    }
    let Some(s) = load(window) else {
        return message::default_procedure(window, message, wparam, lparam, ansi);
    };
    match message {
        LB_FIRST..=LB_LAST => list_message(window, message, wparam, lparam, ansi),
        WM_CREATE => {
            created(window);
            0
        }
        WM_GETDLGCODE => (DLGC_WANTARROWS | DLGC_WANTCHARS) as i32,
        WM_SETFONT => {
            let mut s = s;
            s.font = wparam as usize;
            if s.owner_draw() == OwnerDraw::None {
                s.item_height = font_height(window, s.font);
            }
            s.column_width = 15 * average_width(window, s.font).max(1);
            store(window, &s);
            fit_whole_items(window);
            update_scroll(window);
            if lparam != 0 {
                invalidate(window);
            }
            0
        }
        WM_GETFONT => s.font as i32,
        WM_SETREDRAW => {
            let mut s = s;
            if wparam != 0 {
                s.flags &= !NO_REDRAW;
            } else {
                s.flags |= NO_REDRAW;
            }
            store(window, &s);
            if wparam != 0 {
                update_scroll(window);
                invalidate(window);
            }
            0
        }
        WM_SIZE => {
            fit_whole_items(window);
            if let Some(mut s) = load(window) {
                s.top = s.top.min(most_top(window, &s));
                store(window, &s);
            }
            update_scroll(window);
            if s.multicolumn() {
                invalidate(window);
            }
            0
        }
        WM_ENABLE => {
            invalidate(window);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(window);
            0
        }
        WM_SETFOCUS => {
            let mut s = s;
            s.flags |= FOCUSED;
            store(window, &s);
            let mut marks = Marks::new();
            marks.add(s.caret.min(s.count as i32 - 1), ODA_FOCUS);
            draw_marks(window, &marks);
            notify(window, LBN_SETFOCUS);
            0
        }
        WM_KILLFOCUS => {
            let mut s = s;
            s.flags &= !FOCUSED;
            store(window, &s);
            release(window);
            let mut marks = Marks::new();
            marks.add(s.caret.min(s.count as i32 - 1), ODA_FOCUS);
            draw_marks(window, &marks);
            notify(window, LBN_KILLFOCUS);
            0
        }
        WM_KEYDOWN => {
            key(window, wparam);
            0
        }
        WM_CHAR => {
            let unit = if ansi {
                procedure::char_to_wide(WM_CHAR, wparam)
            } else {
                wparam
            };
            typed(window, unit as u16);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            press(
                window,
                lparam as i16 as i32,
                (lparam >> 16) as i16 as i32,
                message == WM_LBUTTONDBLCLK,
            );
            0
        }
        WM_MOUSEMOVE => {
            drag(window, lparam as i16 as i32, (lparam >> 16) as i16 as i32);
            0
        }
        WM_LBUTTONUP => {
            release(window);
            0
        }
        WM_CAPTURECHANGED => {
            if let Some(mut s) = load(window) {
                s.flags &= !(CAPTURED | DOUBLE);
                store(window, &s);
            }
            0
        }
        WM_VSCROLL if !s.multicolumn() => {
            scroll(window, wparam & 0xFFFF, wparam >> 16);
            0
        }
        WM_HSCROLL if s.multicolumn() => {
            scroll(window, wparam & 0xFFFF, wparam >> 16);
            0
        }
        WM_MOUSEWHEEL => {
            let notches = i32::from((wparam >> 16) as i16) / 120;
            if notches > 0 {
                scroll_by_lines(window, -(3 * notches));
            } else if notches < 0 {
                scroll_by_lines(window, -3 * notches);
            }
            0
        }
        _ => message::default_procedure(window, message, wparam, lparam, ansi),
    }
}

/// The top index moved by `lines` (negative: up).
fn scroll_by_lines(window: usize, lines: i32) {
    let Some(s) = load(window) else {
        return;
    };
    let top = (i64::from(s.top) + i64::from(lines)).max(0) as u32;
    set_top(window, top);
}

/// ListBoxWndProcW: the ListBox class's procedure for a wide message.
pub extern "system" fn list_box_proc_w(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    list_box_procedure(window, message, wparam, lparam, false)
}

/// ListBoxWndProcA: the ListBox class's procedure for a narrow message.
pub extern "system" fn list_box_proc_a(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    list_box_procedure(window, message, wparam, lparam, true)
}
